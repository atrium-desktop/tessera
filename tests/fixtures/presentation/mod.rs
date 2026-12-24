//! Wait for the sampled commit. Physical outputs resolve on the matching
//! flip. Software outputs resolve at submission.
use super::action::Action;
use super::control::{Format, Layout, Picture};
use super::*;
use std::os::unix::net::UnixStream;
use std::sync::OnceLock;
use wp_presentation_feedback::WpPresentationFeedback;

use wayland_client::protocol::{wl_region, wl_subcompositor, wl_subsurface};

use wayland_protocols::wp::color_representation::v1::client::{
    wp_color_representation_manager_v1::WpColorRepresentationManagerV1,
    wp_color_representation_surface_v1::{Coefficients, Range, WpColorRepresentationSurfaceV1},
};
use wayland_protocols::wp::{
    single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1,
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};
delegate_noop!(State: ignore WpColorRepresentationManagerV1);
delegate_noop!(State: ignore WpColorRepresentationSurfaceV1);
delegate_noop!(State: ignore WpSinglePixelBufferManagerV1);
delegate_noop!(State: ignore WpViewporter);
delegate_noop!(State: ignore WpViewport);
mod buffer;
delegate_noop!(State: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(State: ignore wl_subsurface::WlSubsurface);
delegate_noop!(State: ignore wl_region::WlRegion);

impl Dispatch<WpPresentationFeedback, OnceLock<bool>> for State {
    fn event(
        _: &mut Self,
        _: &WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        result: &OnceLock<bool>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wp_presentation_feedback::Event;
        let presented = match event {
            Event::Presented { .. } => true,
            Event::Discarded => false,
            _ => return,
        };
        let _ = result.set(presented);
    }
}

fn wait_presented(
    client: &mut controlled::Client,
    feedback: &WpPresentationFeedback,
    serial: u64,
) -> Result<(), Box<dyn Error>> {
    let result = feedback
        .data::<OnceLock<bool>>()
        .ok_or("missing feedback data")?;
    while result.get().is_none() && !client.state.closed {
        client.queue.blocking_dispatch(&mut client.state)?;
    }
    match result.get() {
        Some(true) => Ok(()),
        Some(false) => Err(format!("discarded presentation checkpoint {serial}").into()),
        None => Err("window closed before presentation".into()),
    }
}

fn attach(surface: &wl_surface::WlSurface, image: Option<&wl_buffer::WlBuffer>) {
    surface.attach(image, 0, 0);
    surface.damage(0, 0, i32::MAX, i32::MAX);
}

pub(super) fn run(args: impl Iterator<Item = String>) -> Result<(), Box<dyn Error>> {
    let Picture {
        scene,
        card,
        size: (w, h),
    } = serde_json::from_str(
        &args
            .into_iter()
            .next()
            .ok_or("missing picture configuration")?,
    )?;
    let fps = scene.fps;
    if !(1..=240).contains(&fps)
        || !(400..=3840).contains(&w)
        || !(240..=2160).contains(&h)
        || w % 2 != 0
        || h % 2 != 0
    {
        return Err("invalid picture dimensions or fps".into());
    }
    let control = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
    let client = controlled::Client::open("Presentation", (w, h), scene.fullscreen)?;
    let qh = client.queue.handle();
    let globals = &client.globals;
    let compositor = &client.compositor;
    let shm = &client.shm;
    let root = client.root.clone();
    let sub: wl_subcompositor::WlSubcompositor = globals.bind(&qh, 1..=1, ())?;
    let child = scene.layout != Layout::Root;
    let (vw, vh) = match scene.layout {
        Layout::Root | Layout::Layer => (w, h),
        Layout::Child | Layout::Cropped => (320, 180),
    };
    let width = if scene.layout == Layout::Cropped {
        240
    } else {
        vw
    };
    let video = if child {
        compositor.create_surface(&qh, ())
    } else {
        root.clone()
    };
    let _role = child.then(|| {
        let role = sub.get_subsurface(&video, &root, &qh, ());
        role.set_position((w - width) / 2, (h - vh) / 2);
        role
    });
    if matches!(scene.format, Format::Nv12 | Format::P010) {
        let manager: WpColorRepresentationManagerV1 = globals.bind(&qh, 1..=1, ())?;
        let color = manager.get_surface(&video, &qh, ());
        color.set_coefficients_and_range(Coefficients::Bt709, Range::Limited);
    }
    let opaque = compositor.create_region(&qh, ());
    opaque.add(0, 0, width, vh);
    video.set_opaque_region(Some(&opaque));
    opaque.destroy();
    let ui = compositor.create_surface(&qh, ());
    let ui_role = sub.get_subsurface(&ui, &root, &qh, ());
    ui_role.set_position(w / 2 - 60, h / 2 - 20);
    let solid = buffer::shm(shm, &qh, (120, 40), &[0, 0, 255, 255].repeat(120 * 40))?;
    let translucent = buffer::shm(shm, &qh, (120, 40), &[0, 0, 128, 128].repeat(120 * 40))?;
    let frames = buffer::pictures(globals, &qh, shm, scene.format, card.as_deref(), (vw, vh))?;
    if scene.layout == Layout::Cropped {
        let viewporter: WpViewporter = globals.bind(&qh, 1..=1, ())?;
        let viewport = viewporter.get_viewport(&video, &qh, ());
        viewport.set_source(40., 0., f64::from(width), f64::from(vh));
    }
    let layer_root = if scene.layout == Layout::Layer {
        let viewporter: WpViewporter = globals.bind(&qh, 1..=1, ())?;
        viewporter
            .get_viewport(&root, &qh, ())
            .set_destination(w, h);
        let manager: WpSinglePixelBufferManagerV1 = globals.bind(&qh, 1..=1, ())?;
        let clear = manager.create_u32_rgba_buffer(0, 0, 0, 0, &qh, 0);
        // Give removal a known reference independent of the desktop wallpaper.
        let blue = manager.create_u32_rgba_buffer(32 << 24, 80 << 24, 200 << 24, u32::MAX, &qh, 0);
        Some((clear, blue))
    } else {
        None
    };
    if matches!(scene.layout, Layout::Child | Layout::Cropped) {
        let page = buffer::shm(
            shm,
            &qh,
            (w, h),
            &[200, 80, 32, 255].repeat((w * h) as usize),
        )?;
        attach(&root, Some(&page));
    }

    let presentation: wp_presentation::WpPresentation = globals.bind(&qh, 1..=1, ())?;
    let mut latest = None;
    client.drive(control, fps, move |client, action, serial| {
        match action {
            Action::Pause => {
                return wait_presented(client, latest.as_ref().ok_or("pause before map")?, serial);
            }
            Action::Frame | Action::Play => {
                if latest.is_none()
                    && let Some((clear, _)) = &layer_root
                {
                    attach(&root, Some(clear));
                }
                // Never serialize the running stream to the output refresh.
                // Pause waits for the last commit, even if its reply arrived early.
                let feedback = presentation.feedback(&video, &qh, OnceLock::<bool>::new());
                attach(&video, Some(&frames[(serial - 1) as usize % frames.len()]));
                if child {
                    video.commit();
                }
                root.commit();
                if latest.is_none() || action == Action::Play {
                    wait_presented(client, &feedback, serial)?;
                }
                latest = Some(feedback);
            }
            Action::Remove if child => {
                latest = None;
                if let Some((_, blue)) = &layer_root {
                    attach(&root, Some(blue));
                }
                attach(&video, None);
                video.commit();
                // An unmapped child cannot be sampled. Observe its parent.
                let feedback = presentation.feedback(&root, &qh, OnceLock::<bool>::new());
                root.commit();
                return wait_presented(client, &feedback, serial);
            }
            _ => {
                attach(
                    &ui,
                    match action {
                        Action::Opaque => Some(&solid),
                        Action::Alpha => Some(&translucent),
                        Action::Hide => None,
                        _ => return Err("unsupported presentation command".into()),
                    },
                );
                // The next video commit applies both synchronized children.
                ui.commit();
            }
        }
        Ok(())
    })
}
