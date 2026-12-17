//! Exercise the real Settings process on a private Wayland connection.
use super::pace_client::Probe;
use std::{
    fs,
    os::fd::OwnedFd,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use tessera_desktop::{
    keybind::Keymap,
    output::{OutputGeometry, OutputMode},
};
use tessera_primitives::{
    Point, WindowId,
    input::{
        ButtonState, InputEvent, PointerAxisFrame, PointerAxisSource,
        PointerGestureEvent as Gesture, SyntheticInputAction as Action,
    },
};
use tessera_wayland::{PresentedSurfaces, Server};

struct Desktop {
    server: Server,
    client: Probe,
    work: tempfile::TempDir,
}

impl Desktop {
    fn start() -> Self {
        let work = tempfile::tempdir().unwrap();
        let dir = work.path();
        let data = dir.join("tessera/avatars");
        fs::create_dir_all(&data).unwrap();
        // A still model makes gesture feedback distinguishable from idle animation.
        fs::copy(
            crate::common::workspace_root().join("data/avatars/default/avatar.vrm"),
            data.join("avatar.vrm"),
        )
        .unwrap();
        Self::launch(work)
    }

    fn launch(work: tempfile::TempDir) -> Self {
        let dir = work.path();
        let mut server = Server::new_without_listener().unwrap();
        server.set_output_geometry(OutputGeometry {
            mode: OutputMode {
                width: 1280,
                height: 880,
                refresh_mhz: 60000,
            },
            ..Default::default()
        });
        let fd = OwnedFd::from(server.connect_client().unwrap());
        let lavapipe = [
            format!("lvp_icd.{}.json", std::env::consts::ARCH),
            "lvp_icd.json".into(),
        ]
        .map(|file| Path::new("/usr/share/vulkan/icd.d").join(file))
        .into_iter()
        .find(|p| p.is_file())
        .unwrap();
        let mut command = Command::new(crate::common::binary("tessera-settings"));
        for key in [
            "HOME",
            "XDG_RUNTIME_DIR",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME",
        ] {
            command.env(key, dir);
        }
        let client = Probe(
            command
                .arg("--socket")
                .arg(dir.join("test.sock"))
                .arg("users")
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("TESSERA_AVATAR_DEBUG_DIR")
                .env_remove("TESSERA_AVATAR_DEBUG_ASSETS")
                .env("WAYLAND_SOCKET", "0")
                .stdin(Stdio::from(fd))
                .env("VK_DRIVER_FILES", lavapipe)
                .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null")
                .env("LC_ALL", "C")
                .stderr(fs::File::create(dir.join("log")).unwrap())
                .spawn()
                .unwrap(),
        );
        Self {
            server,
            client,
            work,
        }
    }

    // Read the buffer submitted by the child. Only grant callbacks after
    // sampling, so press and release cannot collapse into one input snapshot.
    fn wait(&mut self, stage: &str, accept: impl Fn(&Picture) -> bool) -> Picture {
        let start = Instant::now();
        let mut last = None;
        loop {
            self.server.dispatch();
            assert!(
                self.client.0.try_wait().unwrap().is_none()
                    && start.elapsed() < Duration::from_secs(10),
                "{stage}: last frame {last:?}\n{}",
                fs::read_to_string(self.work.path().join("log")).unwrap()
            );
            if let [frame] = self.server.toplevel_frames().as_slice()
                && let Some(window) = frame.window
                && !frame.pixels.is_empty()
            {
                let surface = frame.id;
                let picture = Picture::measure(
                    window,
                    frame.generation,
                    frame.width as usize,
                    &frame.pixels,
                );
                self.server
                    .acknowledge_presented_surface_damage([&surface], false);
                self.server.send_frame_callbacks(
                    self.server.monotonic_ms(),
                    PresentedSurfaces::Sampled {
                        ids: &[surface],
                        drew_preview_sources: false,
                    },
                );
                self.server.release_retired_buffers_on_outputs(None, &[]);
                if accept(&picture) {
                    return picture;
                }
                last = Some(picture);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn action(&mut self, id: WindowId, action: Action) {
        let events = self.server.prepare_synthetic_input(id, &[action]).unwrap();
        self.server.forward_input(&events, &Keymap::default());
    }

    fn click(&mut self, frame: &Picture, position: Point) {
        self.action(
            frame.window,
            Action::PointerButton {
                position: Some(position),
                button: 0x110,
                state: ButtonState::Pressed,
            },
        );
        self.wait("button press", |p| p.generation > frame.generation);
        self.action(
            frame.window,
            Action::PointerButton {
                position: None,
                button: 0x110,
                state: ButtonState::Released,
            },
        );
    }

    fn gesture(&mut self, event: Gesture) {
        self.server.pointer_gesture_event(&event);
    }

    fn open_editor(&mut self) -> Picture {
        let account = self.wait("account thumbnail", |p| p.area > 400);
        self.server.focus_surface_by_id(account.window);
        self.click(
            &account,
            Point {
                x: account.x as i32,
                y: account.y as i32,
            },
        );
        self.wait("editor preview", |p| {
            p.save.is_some() && p.area > account.area * 2
        })
    }

    fn axis(&mut self, frame: PointerAxisFrame) {
        self.server
            .forward_input(&[InputEvent::PointerAxis(frame)], &Keymap::default());
    }

    fn zoom(&mut self, fingers: u32, scales: &[f32]) {
        let time = self.server.monotonic_ms();
        self.gesture(Gesture::PinchBegin { time, fingers });
        for &scale in scales {
            self.gesture(Gesture::PinchUpdate {
                time,
                scale,
                dx: 0.,
                dy: 0.,
                rotation: 0.,
            });
        }
    }

    fn end(&mut self, cancelled: bool) {
        self.gesture(Gesture::PinchEnd {
            time: self.server.monotonic_ms(),
            cancelled,
        });
    }
}

#[derive(Debug)]
struct Picture {
    window: WindowId,
    generation: u64,
    save: Option<Point>,
    area: usize,
    x: f32,
    y: f32,
}

impl Picture {
    // The fixture's warm face is surrounded by black hair. Use area and
    // centroid in the preview, allowing variation in GPU rasterization.
    fn measure(window: WindowId, generation: u64, width: usize, pixels: &[u8]) -> Self {
        let mut area = 0;
        let (mut sx, mut sy) = (0, 0);
        for (y, row) in pixels
            .chunks_exact(width * 4)
            .enumerate()
            .take(280)
            .skip(66)
        {
            for (x, p) in row.chunks_exact(4).enumerate().take(704).skip(490) {
                let (b, g, r) = (p[0], p[1], p[2]);
                if r > 170 && r.saturating_sub(b) > 40 && r.saturating_sub(g) > 15 {
                    area += 1;
                    sx += x;
                    sy += y;
                }
            }
        }
        // Locate the filled primary button below the preview. Its row
        // moves when the section selector wraps at compact widths.
        let mut blue = 0;
        let (mut bx, mut by) = (0, 0);
        for (y, row) in pixels
            .chunks_exact(width * 4)
            .enumerate()
            .take(440)
            .skip(330)
        {
            for (x, p) in row.chunks_exact(4).enumerate().take(560).skip(280) {
                if p[0].saturating_sub(p[2]) > 80 && p[0] > 185 {
                    blue += 1;
                    bx += x;
                    by += y;
                }
            }
        }
        let save = (blue > 500).then(|| Point {
            x: (bx / blue) as i32,
            y: (by / blue) as i32,
        });
        Self {
            save,
            window,
            generation,
            area,
            x: sx as f32 / area.max(1) as f32,
            y: sy as f32 / area.max(1) as f32,
        }
    }
}

// Recorded with libinput 1.31.0 on Linux 6.12 in an isolated QEMU guest.
// Type-B uinput touchpad, 40 units/mm, 12 ms between reports. Two contacts
// starting at (1450,1000) and (2550,1000) spread by 20 units each per report.
// Scales are absolute relative to gesture start, never multiplicative deltas.
const PINCH: [f32; 12] = [
    1.065574, 1.098361, 1.131148, 1.163934, 1.196721, 1.229508, 1.262295, 1.295082, 1.327869,
    1.360656, 1.393443, 1.42623,
];
// Two contacts translate by (12,12) per report. After the detection threshold,
// libinput emits ten equal scroll updates and a stop for both axes.
const PAN: f32 = 3.154961;
const PAN_COUNT: usize = 10;
const EDGE: f64 = 212.0;

fn stop(time: u32) -> PointerAxisFrame {
    let mut frame = PointerAxisFrame::from_values(time, Some(PointerAxisSource::Finger), 0., 0.);
    frame.horizontal.stop = true;
    frame.vertical.stop = true;
    frame
}

#[test]
fn settings_touchpad_gestures() {
    let mut d = Desktop::start();
    let original = d.open_editor();
    d.zoom(2, &[1.5]);
    d.wait("pinch preview", |p| p.area > original.area * 3 / 2);
    d.end(true);
    d.wait("cancel restores framing", |p| {
        p.area.abs_diff(original.area) < original.area / 20
    });
    // An unrelated gesture must not change the baseline used by the next one.
    d.zoom(3, &[0.5]);
    d.end(false);
    d.zoom(2, &PINCH);
    d.end(false);
    let zoomed = d.wait("accepted pinch", |p| p.area > original.area * 3 / 2);
    for _ in 0..PAN_COUNT {
        d.axis(PointerAxisFrame::from_values(
            d.server.monotonic_ms(),
            Some(PointerAxisSource::Finger),
            PAN,
            PAN,
        ));
    }
    d.axis(stop(d.server.monotonic_ms()));
    let moved = d.wait("two-finger pan", |p| {
        p.x < zoomed.x - 20.
            && p.y < zoomed.y - 20.
            && p.area.abs_diff(zoomed.area) < zoomed.area / 10
    });
    d.click(&moved, moved.save.expect("Save and use button"));
    let root = d.work.path().join("tessera/avatars");
    let marker = root.join("selected-portrait");
    d.wait("profile committed", |_| marker.is_file());
    let selected = fs::read_to_string(marker).unwrap();
    let profile = root
        .join("profiles")
        .join(selected.strip_prefix("vrm:").unwrap())
        .join("presentation.json");
    let read_camera = || {
        let record: serde_json::Value =
            serde_json::from_slice(&fs::read(&profile).unwrap()).unwrap();
        record["presentation"]["camera"].clone()
    };
    let camera = read_camera();

    // Allow for the Wayland wire format's 1/256-unit precision.
    let height = 0.25 / f64::from(*PINCH.last().unwrap());
    let offset = f64::from(PAN) * PAN_COUNT as f64 / EDGE;
    for (field, expected) in [
        ("visible_height_ratio", height),
        ("horizontal_offset_ratio", -offset * height),
        ("center_from_top_ratio", 0.48 + offset),
    ] {
        let actual = camera[field].as_f64().unwrap();
        assert!(
            (actual - expected).abs() < 0.001,
            "{field}: expected {expected}, saved {actual}"
        );
    }

    // A fresh process must reconstruct the same composition from disk.
    drop(d.client);
    drop(d.server);
    let mut d = Desktop::launch(d.work);
    let restored = d.open_editor();
    assert!(restored.area.abs_diff(moved.area) < moved.area / 50);
    assert!((restored.x - moved.x).abs() < 1. && (restored.y - moved.y).abs() < 1.);

    // A frame without a source after a finger stop uses normal wheel zoom.
    d.axis(stop(d.server.monotonic_ms()));
    d.axis(PointerAxisFrame::from_values(
        d.server.monotonic_ms(),
        None,
        0.,
        90.,
    ));
    let wheel = d.wait("finger source cleared on stop", |p| {
        p.area < restored.area * 3 / 4 && p.area > 0
    });

    // Cropping a panned face could also reduce its visible area. Require
    // a zoom-only change in the second profile commit as well.
    d.click(&wheel, wheel.save.expect("Save and use after wheel zoom"));
    d.wait("wheel profile committed", |_| read_camera() != camera);
    let updated = read_camera();
    let expected = camera["visible_height_ratio"].as_f64().unwrap() * (90.0_f64 * 0.003).exp();
    assert!((updated["visible_height_ratio"].as_f64().unwrap() - expected).abs() < 0.001);
    for key in [
        "horizontal_offset_ratio",
        "center_from_top_ratio",
        "yaw",
        "pitch",
    ] {
        assert_eq!(updated[key], camera[key], "wheel changed {key}");
    }
}
