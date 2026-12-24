#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum Format {
    #[serde(rename = "shm")]
    Shm,
    #[serde(rename = "XR24")]
    Xr24,
    #[serde(rename = "NV12")]
    Nv12,
    P010,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    Child,
    Root,
    /// Full-size child above a transparent single-pixel root.
    Layer,
    /// Centered child cropped horizontally with wp_viewport.
    Cropped,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Scene {
    pub format: Format,
    pub layout: Layout,
    pub fps: u32,
    pub fullscreen: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Picture {
    pub scene: Scene,
    pub card: Option<std::path::PathBuf>,
    pub size: (i32, i32),
}
