//! The published shell scene is also the source of a cropped panel's display list.
//! Retain one snapshot for drawing and hit testing, including last-good fallback.
use crate::ShellError;
use optics_ui::{Ui, sys};
use std::{ffi::c_void, ptr::NonNull};

pub(crate) struct Scene(NonNull<sys::optics_ui_scene_snapshot>);

fn checked(result: sys::optics_gfx_result) -> Result<(), ShellError> {
    if result == sys::optics_gfx_result::OPTICS_GFX_OK {
        return Ok(());
    }
    let detail = optics_gfx::ErrorInfo::last().filter(|info| info.code as i32 == result as i32);
    Err(ShellError::Scene(detail.map_or_else(
        || format!("{result:?}"),
        |info| info.to_string(),
    )))
}

impl Scene {
    pub(crate) fn capture(ui: &mut Ui) -> Result<Self, ShellError> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: the UI has finished its frame. Success returns an owned snapshot.
        checked(unsafe { sys::optics_ui_snapshot_create(ui.as_raw(), &mut raw) })?;
        NonNull::new(raw)
            .map(Self)
            .ok_or_else(|| ShellError::Scene("empty UI snapshot".into()))
    }

    pub(crate) fn activate(&self, ui: &mut Ui) -> Result<(), ShellError> {
        // SAFETY: both handles are live; Optics checks the owning UI and generation.
        checked(unsafe { sys::optics_ui_snapshot_activate(ui.as_raw(), self.0.as_ptr()) })
    }

    /// The caller owns a live, open canvas pass. The UI display list encodes
    /// its own device scale. A parent list translates its *physical* pixels
    /// while leaving logical layout and hit testing in the output's coordinates.
    pub(crate) unsafe fn draw(
        &self,
        canvas: *mut c_void,
        offset: (f32, f32),
    ) -> Result<(), ShellError> {
        if offset == (0.0, 0.0) {
            return checked(unsafe {
                sys::optics_ui_snapshot_submit(self.0.as_ptr(), canvas.cast())
            });
        }
        let mut encoder = optics_gfx::Encoder::new().map_err(ShellError::Graphics)?;
        encoder.translate(-offset.0, -offset.1);
        // SAFETY: the immutable child is borrowed from our owned snapshot. The
        // encoder retains it; the canvas in turn retains the submitted parent.
        unsafe {
            let child = sys::optics_ui_snapshot_display_list(self.0.as_ptr());
            optics_gfx::Error::check_raw(optics_gfx::sys::optics_gfx_encoder_draw_display_list(
                encoder.as_raw(),
                child.cast(),
            ))
            .map_err(ShellError::Graphics)?;
            let parent = encoder.finish().map_err(ShellError::Graphics)?;
            let opts = optics_gfx::sys::optics_gfx_canvas_submit_display_list_opts {
                list: parent.as_raw(),
                bindings: std::ptr::null(),
                binding_count: 0,
            };
            optics_gfx::Error::check_raw(optics_gfx::sys::optics_gfx_canvas_submit_display_list(
                canvas.cast(),
                &opts,
            ))
            .map_err(ShellError::Graphics)
        }
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        // SAFETY: this is the reference returned by capture.
        unsafe { sys::optics_ui_snapshot_release(self.0.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cropped_scene_pixels_match_the_full_scene_at_each_device_scale() {
        fn raster(scene: &Scene, w: u32, h: u32, offset: (f32, f32)) -> (usize, Vec<u8>) {
            let mut canvas = optics_gfx::Canvas::new_cpu(w, h, 1.0).unwrap();
            let pass = canvas
                .begin_session(
                    (),
                    optics_gfx::CanvasPassOptions {
                        clear: Some(0),
                        ..Default::default()
                    },
                )
                .unwrap();
            // SAFETY: both canvases are live CPU passes for this headless UI.
            unsafe {
                scene.draw(pass.as_raw().cast(), offset).unwrap();
            }
            pass.end().unwrap();
            let (_, _, stride, pixels) = canvas.read_pixels().unwrap();
            (stride as usize, pixels)
        }

        for scale in [1.0, 1.25, 2.0] {
            let mut ui = Ui::headless().unwrap();
            ui.set_scale(scale);
            ui.frame(&optics_ui::Input::new((200.0, 120.0), 0.016), |f| {
                f.clip_begin(optics_ui::Rect {
                    x: 12.0,
                    y: 8.0,
                    w: 50.0,
                    h: 20.0,
                });
                f.button("Panel");
                f.clip_end();
            });
            let scene = Scene::capture(&mut ui).unwrap();
            let (stride, full) = raster(&scene, 400, 240, (0.0, 0.0));
            let (x, y) = (8, 5);
            let (cropped_stride, cropped) = raster(&scene, 128, 80, (x as f32, y as f32));
            assert!(
                cropped.chunks_exact(4).any(|px| px[3] > 0),
                "no visible panel ink at {scale}x"
            );
            assert!(cropped.chunks_exact(4).any(|px| px[3] == 0));
            for row in 0..80 {
                let start = (y + row) * stride + x * 4;
                assert_eq!(
                    &cropped[row * cropped_stride..row * cropped_stride + 128 * 4],
                    &full[start..start + 128 * 4],
                    "row {row} at {scale}x"
                );
            }
        }
    }
}
