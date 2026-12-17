//! VRM avatar path: load the `.glb`-backed model and render it offscreen to a
//! portrait texture already circle-masked in its alpha channel.
//!
//! VRM 0.x and VRM 1.0 are both binary glTF containers, so the model loads
//! through `tessera_scene::Scene::from_glb_with_materials`, including its
//! embedded base-colour textures and per-primitive alpha/culling state. VRMA
//! motion-library clips are bound by humanoid bone identity, retargeted from
//! their source T-pose, sampled on the CPU, and skinned on the GPU.
//!
//! Rendering follows the established offscreen pattern: a depth-tested scene
//! pass updates one reusable sampleable render target, which a Canvas pass
//! then blits through an analytic rounded-rect clip into the published
//! texture. Hosts composite it directly without their own clip; animation
//! never performs a GPU→CPU readback or texture re-upload.

use std::path::{Path, PathBuf};

use optics_gfx::{Canvas, ColorLoad, Format, Image, Surface, Target};
use tessera_scene::{Bounds, Camera, MaterialTarget, Scene, SceneLight};

#[cfg(debug_assertions)]
use super::super::mask::circle_mask_premultiplied;
use super::ATLAS_SIZE;
use super::motion::{MotionInfo, MotionLibrary};

/// Caller-owned parameters for framing a VRM in the square offscreen target.
///
/// Ratios are relative to the model's measured height, so one profile remains
/// useful across VRMs with different authored scales. The renderer follows
/// animated head translation while preserving this composition.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VrmCamera {
    pub yaw: f32,
    pub pitch: f32,
    /// Vertical perspective field of view in degrees, in `(1, 179)`.
    pub vertical_fov_degrees: f32,
    /// Fraction of total model height visible in the square portrait.
    pub visible_height_ratio: f32,
    /// Optical center measured down from the top of the visible frame.
    pub center_from_top_ratio: f32,
    /// Horizontal target offset as a fraction of total model height.
    pub horizontal_offset_ratio: f32,
}

impl Default for VrmCamera {
    fn default() -> Self {
        Self::new(28., 0.25, 0.48, 0.)
    }
}

impl VrmCamera {
    /// Construct camera parameters for a normalized portrait composition.
    pub const fn new(
        vertical_fov_degrees: f32,
        visible_height_ratio: f32,
        center_from_top_ratio: f32,
        horizontal_offset_ratio: f32,
    ) -> Self {
        Self {
            yaw: 0.,
            pitch: 0.,
            vertical_fov_degrees,
            visible_height_ratio,
            center_from_top_ratio,
            horizontal_offset_ratio,
        }
    }

    pub(crate) fn validate(self) -> Result<Self, CameraError> {
        if !self.vertical_fov_degrees.is_finite()
            || !(1.0..179.0).contains(&self.vertical_fov_degrees)
        {
            return Err(CameraError::VerticalFov(self.vertical_fov_degrees));
        }
        if !self.visible_height_ratio.is_finite() || self.visible_height_ratio <= 0.0 {
            return Err(CameraError::VisibleHeight(self.visible_height_ratio));
        }
        if !self.center_from_top_ratio.is_finite() {
            return Err(CameraError::CenterFromTop(self.center_from_top_ratio));
        }
        if !self.horizontal_offset_ratio.is_finite() {
            return Err(CameraError::HorizontalOffset(self.horizontal_offset_ratio));
        }
        if !(-180.0..=180.0).contains(&self.yaw) || !(-85.0..=85.0).contains(&self.pitch) {
            return Err(CameraError::Orbit);
        }
        Ok(self)
    }
}

/// Invalid caller-provided VRM camera parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CameraError {
    Orbit,
    VerticalFov(f32),
    VisibleHeight(f32),
    CenterFromTop(f32),
    HorizontalOffset(f32),
}

impl std::fmt::Display for CameraError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Orbit => f.write_str("invalid camera orbit"),
            Self::VerticalFov(v) => {
                write!(
                    f,
                    "vertical FOV must be finite and between 1 and 179 degrees, got {v}"
                )
            }
            Self::VisibleHeight(v) => {
                write!(
                    f,
                    "visible-height ratio must be finite and positive, got {v}"
                )
            }
            Self::CenterFromTop(v) => {
                write!(f, "center-from-top ratio must be finite, got {v}")
            }
            Self::HorizontalOffset(v) => {
                write!(f, "horizontal-offset ratio must be finite, got {v}")
            }
        }
    }
}

impl std::error::Error for CameraError {}

/// What the loaded VRM model can do regarding VRMA animation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationSupport {
    /// One or more VRMA clips can advance frame-to-frame (skinning and
    /// animation are available in the scene graph and the model exposes a
    /// humanoid rig).
    Animated,
    /// The model loaded without a usable VRMA clip and remains in its rest
    /// pose. Honest degradation rather than silent freezing.
    Static,
}

/// Errors specific to loading or rendering a VRM model.
#[derive(Debug)]
pub enum VrmError {
    Camera(CameraError),
    Io(PathBuf, std::io::Error),
    Gltf(PathBuf, tessera_scene::LoadError),
    /// The model has no measurable bounding box, so a framing camera cannot
    /// be computed. Usually an empty or corrupt glTF.
    NoBounds(PathBuf),
    Animation(PathBuf, tessera_scene::Error),
    MotionDirectory(PathBuf),
    MotionFile(PathBuf),
    MotionName(PathBuf),
    DuplicateMotion(String, PathBuf, PathBuf),
    MotionDuration(PathBuf, f32),
    MotionChannels(PathBuf),
    Render(PathBuf, optics_gfx::Error),
}

impl std::fmt::Display for VrmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Camera(err) => write!(f, "invalid VRM camera: {err}"),
            Self::Io(path, _) => write!(f, "read {path:?}"),
            Self::Gltf(path, _) => write!(f, "vrm model {path:?}"),
            Self::NoBounds(path) => write!(f, "vrm model {path:?} has no measurable bounds"),
            Self::Animation(path, _) => write!(f, "vrma clip {path:?}"),
            Self::MotionDirectory(path) => {
                write!(f, "avatar motion path {path:?} must be a directory")
            }
            Self::MotionFile(path) => {
                write!(f, "avatar motion path {path:?} must be a regular file")
            }
            Self::MotionName(path) => write!(
                f,
                "avatar motion {path:?} must use a lowercase ASCII name beginning with a letter"
            ),
            Self::DuplicateMotion(name, a, b) => {
                write!(f, "duplicate avatar motion {name:?}: {a:?} and {b:?}")
            }
            Self::MotionDuration(path, d) => {
                write!(f, "avatar motion {path:?} has invalid duration {d}")
            }
            Self::MotionChannels(path) => {
                write!(f, "avatar motion {path:?} has no retargetable channels")
            }
            Self::Render(path, _) => write!(f, "render vrm model {path:?}"),
        }
    }
}

impl std::error::Error for VrmError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(_, err) => Some(err),
            Self::Gltf(_, err) => Some(err),
            Self::Animation(_, err) => Some(err),
            Self::Render(_, err) => Some(err),
            _ => None,
        }
    }
}

impl From<CameraError> for VrmError {
    fn from(err: CameraError) -> Self {
        Self::Camera(err)
    }
}

/// A loaded VRM model with persistent animation and offscreen render state.
pub struct Model {
    scene: Scene,
    motions: MotionLibrary,
    pose_changed: bool,
    bounds: Bounds,
    rest_head: Option<[f32; 3]>,
    camera: VrmCamera,
    surface: Surface,
    /// One canvas serves both the circular mask blit and the debug dump.
    canvas: Canvas,
    depth: Target,
    /// Raw scene-pass output, before the circular mask.
    rendered: Image,
    /// `rendered` re-rendered through an analytic circular clip; this is the
    /// texture hosts composite.
    texture: Image,
    source_path: PathBuf,
}

impl Model {
    /// Load `path` as a VRM/glTF model and prepare its render material.
    pub fn build(
        device: &Device,
        path: &Path,
        animation_path: Option<&Path>,
        camera: VrmCamera,
    ) -> Result<Self, VrmError> {
        let camera = camera.validate()?;
        let bytes = std::fs::read(path).map_err(|error| VrmError::Io(path.to_path_buf(), error))?;
        let scene = Scene::from_glb_with_materials_and_decoder(
            device,
            &bytes,
            MaterialTarget {
                color_format: TARGET_FORMAT,
                depth_format: DEPTH_FORMAT,
            },
            |_mime, encoded| {
                let img = tessera_image::decode_memory(encoded).map_err(|e| e.to_string())?;
                Ok(tessera_scene::DecodedImage {
                    width: img.width(),
                    height: img.height(),
                    rgba: img.into_raw(),
                })
            },
        )
        .map_err(|error| VrmError::Gltf(path.to_path_buf(), error))?;
        let bounds = scene
            .bounds()
            .ok_or_else(|| VrmError::NoBounds(path.to_path_buf()))?;
        let rest_head = scene.humanoid_bone_position("head");
        let motions = MotionLibrary::load(
            &scene,
            path.parent().unwrap_or_else(|| Path::new(".")),
            animation_path,
        )?;
        let surface = Surface::offscreen(device, ATLAS_SIZE, ATLAS_SIZE)
            .map_err(|error| VrmError::Render(path.to_path_buf(), error))?;
        let canvas =
            Canvas::new(&surface).map_err(|error| VrmError::Render(path.to_path_buf(), error))?;
        let depth = Target::depth(device, ATLAS_SIZE, ATLAS_SIZE, DEPTH_FORMAT)
            .map_err(|error| VrmError::Render(path.to_path_buf(), error))?;
        let rendered = Image::render_target(device, ATLAS_SIZE, ATLAS_SIZE, TARGET_FORMAT)
            .map_err(|error| VrmError::Render(path.to_path_buf(), error))?;
        let texture = Image::render_target(device, ATLAS_SIZE, ATLAS_SIZE, TARGET_FORMAT)
            .map_err(|error| VrmError::Render(path.to_path_buf(), error))?;
        let mut model = Self {
            scene,
            motions,
            pose_changed: false,
            bounds,
            rest_head,
            camera,
            surface,
            canvas,
            depth,
            rendered,
            texture,
            source_path: path.to_path_buf(),
        };
        model.render()?;
        Ok(model)
    }

    /// Report whether VRMA animation can advance for this model.
    #[must_use]
    pub fn animation_support(&self) -> AnimationSupport {
        if !self.motions.is_empty() {
            AnimationSupport::Animated
        } else {
            AnimationSupport::Static
        }
    }

    pub fn set_camera(&mut self, camera: VrmCamera) -> Result<bool, VrmError> {
        let camera = camera.validate()?;
        if camera == self.camera {
            return Ok(false);
        }
        self.camera = camera;
        self.render()?;
        Ok(true)
    }

    /// The VRM portrait texture, masked in its alpha channel during the final
    /// offscreen blit. Hosts remain free to apply their own geometric crop as
    /// part of the surrounding presentation.
    #[must_use]
    pub fn texture(&self) -> &Image {
        &self.texture
    }

    #[must_use]
    pub fn motions(&self) -> Vec<MotionInfo> {
        self.motions.infos()
    }

    #[must_use]
    pub fn current_motion(&self) -> Option<&str> {
        self.motions.current_name()
    }

    pub(in crate::persona::portrait) fn idle(
        &mut self,
        binding: &crate::persona::portrait::Binding,
    ) {
        self.motions.bind_idle(binding);
        self.pose_changed = true;
    }
    pub fn play_motion(&mut self, name: &str) -> bool {
        self.motions.play(name)
    }

    pub fn play_random_action(&mut self) -> Option<&str> {
        self.motions.play_random_action()
    }

    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.motions.is_playing()
    }

    /// Advance the selected clip and refresh the reusable GPU texture. Returns
    /// `Ok(false)` for a rest-pose model so hosts can stay event-driven.
    pub fn advance(&mut self, delta_seconds: f32) -> Result<bool, VrmError> {
        if !self.motions.advance(delta_seconds) && !self.pose_changed {
            return Ok(false);
        }
        self.render()?;
        Ok(true)
    }

    pub(in crate::persona::portrait) fn preview(
        &mut self,
        camera: VrmCamera,
        delta: f32,
    ) -> Result<bool, VrmError> {
        let camera = camera.validate()?;
        self.pose_changed |= camera != self.camera;
        self.camera = camera;
        self.advance(delta)
    }
    fn render(&mut self) -> Result<(), VrmError> {
        self.pose_changed = false;
        if let Some((animation, elapsed, animation_path)) = self.motions.sample() {
            self.scene
                .apply_animation(animation, elapsed, false)
                .map_err(|error| VrmError::Animation(animation_path.to_path_buf(), error))?;
        } else {
            self.scene.reset_pose();
        }
        let mut frame = self
            .surface
            .begin_frame()
            .map_err(|error| VrmError::Render(self.source_path.clone(), error))?;
        let pass = frame
            .begin_image_render_pass(&self.rendered, &self.depth, ColorLoad::Clear([0.0; 4]))
            .map_err(|error| VrmError::Render(self.source_path.clone(), error))?;
        let head_offset = self
            .rest_head
            .zip(self.scene.humanoid_bone_position("head"))
            .map(|(rest, current)| {
                [
                    current[0] - rest[0],
                    current[1] - rest[1],
                    current[2] - rest[2],
                ]
            })
            .unwrap_or([0.0; 3]);
        let camera = framing_camera(self.bounds, 1.0, head_offset, self.camera);
        // A soft key close to the portrait camera keeps facial planes readable.
        // `direction` is the direction light travels, hence +Z for a camera on
        // the model's -Z/front side.
        let light = SceneLight {
            direction: [0.25, -0.55, 1.0],
            color: [1.0, 0.97, 0.94],
            ambient: 0.22,
        };
        self.scene.draw_materials(&pass, &camera, Some(&light));
        pass.end();
        // Blit the scene through an analytic circular clip into the published
        // texture, so hosts (including the optics-ui-based Control Center, which
        // cannot clip images to a circle) composite it without their own
        // mask. The radius of half the edge makes the rrect a full circle.
        let session = self
            .canvas
            .begin_session(
                optics_gfx::ImageTarget {
                    frame: &mut frame,
                    image: &mut self.texture,
                },
                optics_gfx::CanvasPassOptions {
                    clear: Some(optics_gfx::rgba(0, 0, 0, 0)),
                    ..Default::default()
                },
            )
            .map_err(|error| VrmError::Render(self.source_path.clone(), error))?;
        // Circular (curvature 0.0) clip: the portrait atlas is a disc, not a
        // squircle (Optics ADR-0175 unified image draws).
        session.draw_image_with(
            &self.rendered,
            (0.0, 0.0, ATLAS_SIZE as f32, ATLAS_SIZE as f32),
            &optics_gfx::ImageDrawOpts {
                radii: optics_gfx::CornerRadii::uniform(ATLAS_SIZE as f32 * 0.5),
                curvature: 0.0,
                ..Default::default()
            },
        );
        session
            .end()
            .map_err(|error| VrmError::Render(self.source_path.clone(), error))?;
        // The lock screen samples `texture()` directly. Only an explicitly
        // requested debug dump adds the GPU copy to the readable surface;
        // release builds have neither this pass nor a CPU readback path.
        #[cfg(debug_assertions)]
        if std::env::var_os("TESSERA_AVATAR_DEBUG_DUMP").is_some() {
            let session = self
                .canvas
                .begin_session(
                    &mut frame,
                    optics_gfx::CanvasPassOptions {
                        clear: Some(optics_gfx::rgba(0, 0, 0, 0)),
                        ..Default::default()
                    },
                )
                .map_err(|error| VrmError::Render(self.source_path.clone(), error))?;
            session.draw_image(
                &self.rendered,
                0.0,
                0.0,
                ATLAS_SIZE as f32,
                ATLAS_SIZE as f32,
            );
            session
                .end()
                .map_err(|error| VrmError::Render(self.source_path.clone(), error))?;
        }
        frame
            .submit()
            .and_then(optics_gfx::SubmittedFrame::present)
            .map_err(|error| VrmError::Render(self.source_path.clone(), error))?;

        #[cfg(debug_assertions)]
        if let Some(path) = std::env::var_os("TESSERA_AVATAR_DEBUG_DUMP") {
            let mut pixels = vec![0u8; (ATLAS_SIZE as usize) * (ATLAS_SIZE as usize) * 4];
            if let Err(error) = self.surface.read_pixels(&mut pixels) {
                log::warn!("avatar: could not read debug preview {path:?}: {error}");
            } else if let Some(square) =
                tessera_image::RgbaImage::from_raw(ATLAS_SIZE, ATLAS_SIZE, pixels)
            {
                let masked = circle_mask_premultiplied(&square);
                if let Err(error) = masked.save_png(&path) {
                    log::warn!("avatar: could not write debug preview {path:?}: {error}");
                }
            }
        }
        Ok(())
    }
}

/// Compute a portrait camera from model bounds and caller-owned normalized
/// composition parameters.
fn framing_camera(
    bounds: Bounds,
    aspect: f32,
    tracking_offset: [f32; 3],
    config: VrmCamera,
) -> Camera {
    let frame = portrait_frame(bounds, aspect, config);
    let height = (bounds.max[1] - bounds.min[1]).max(0.001);
    let center_x = (bounds.min[0] + bounds.max[0]) * 0.5 + height * config.horizontal_offset_ratio;
    let center_z = (bounds.min[2] + bounds.max[2]) * 0.5;
    let center = [
        center_x + tracking_offset[0],
        frame.center_y + tracking_offset[1],
        center_z + tracking_offset[2],
    ];
    // VRM's humanoid forward axis is -Z, so the camera belongs on the -Z
    // side looking toward +Z. A +Z eye shows the back of a conforming avatar.
    let (sy, cy) = config.yaw.to_radians().sin_cos();
    let (sp, cp) = config.pitch.to_radians().sin_cos();
    let radius = frame.distance + frame.depth * 0.5;
    let eye = [
        center[0] + radius * sy * cp,
        center[1] + radius * sp,
        center[2] - radius * cy * cp,
    ];
    let near = (radius - height).max(0.01);
    let far = radius + height * 2.0 + 1.0;
    let fov_y = config.vertical_fov_degrees.to_radians();
    let mut camera = Camera::perspective(fov_y, aspect, near, far);
    camera.look_at(eye, center, [0.0, 1.0, 0.0]);
    camera
}

#[derive(Clone, Copy, Debug)]
struct PortraitFrame {
    center_y: f32,
    distance: f32,
    depth: f32,
}

fn portrait_frame(bounds: Bounds, aspect: f32, config: VrmCamera) -> PortraitFrame {
    let height = (bounds.max[1] - bounds.min[1]).max(0.001);
    let depth = (bounds.max[2] - bounds.min[2]).max(0.001);
    let visible_height = height * config.visible_height_ratio;
    // Deliberately ignore the full model width: humanoid bind poses commonly
    // extend both arms into a T-pose, which would zoom a portrait out until it
    // showed the torso. The circle is allowed to crop arms beyond the shoulder.
    let fitted_height = visible_height / aspect.clamp(0.75, 1.0);
    let center_y = bounds.max[1] - fitted_height * config.center_from_top_ratio;
    let fov_y = config.vertical_fov_degrees.to_radians();
    let distance = (fitted_height * 0.5) / (fov_y * 0.5).tan();
    PortraitFrame {
        center_y,
        distance,
        depth,
    }
}

const TARGET_FORMAT: Format = Format::Rgba8Unorm;
const DEPTH_FORMAT: Format = Format::D32Sfloat;

// The gfx Device type alias; kept out of the public surface for clarity.
use optics_gfx::Device;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_body_bounds_become_a_head_and_shoulders_crop() {
        let bounds = Bounds {
            min: [-0.81, 0.0, -0.16],
            max: [0.81, 1.77, 0.16],
        };
        let frame = portrait_frame(bounds, 1.0, VrmCamera::new(28.0, 0.25, 0.48, 0.0));
        // The optical center sits around the upper chest/face, never at the
        // full-body midpoint (0.885 for this fixture).
        assert!(frame.center_y > 1.50);
        assert!(frame.center_y < 1.62);
        assert!(frame.distance > 0.7);
        assert!(frame.distance < 1.2);
    }

    #[test]
    fn caller_camera_rejects_non_finite_and_impossible_values() {
        assert!(matches!(
            VrmCamera::new(0.0, 0.25, 0.48, 0.0).validate(),
            Err(CameraError::VerticalFov(0.0))
        ));
        assert!(matches!(
            VrmCamera::new(28.0, f32::NAN, 0.48, 0.0).validate(),
            Err(CameraError::VisibleHeight(value)) if value.is_nan()
        ));
    }
}
