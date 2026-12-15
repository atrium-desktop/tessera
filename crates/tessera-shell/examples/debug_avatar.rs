//! Render the ignored source-tree VRM fixture with an explicit caller camera.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var_os("TESSERA_AVATAR_DEBUG_ASSETS").is_none()
        && std::env::var_os("TESSERA_AVATAR_DEBUG_DIR").is_none()
    {
        return Err(
            "set TESSERA_AVATAR_DEBUG_ASSETS=1 or TESSERA_AVATAR_DEBUG_DIR for debug-assets".into(),
        );
    }
    let device = optics_gfx::Device::new(true, &[], &[], 1)?;
    let directory = std::env::var_os("TESSERA_AVATAR_DEBUG_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tessera-avatar/assets/debug")
        });
    let motion = directory.join("avatar.vrma");
    let config = tessera_avatar::persona::PortraitConfig::new(vec![
        tessera_avatar::persona::PortraitCandidate::Vrm {
            model: directory.join("avatar.vrm"),
            legacy_motion: motion,
        },
    ]);
    let mut portrait = tessera_avatar::persona::Portrait::load(
        &device,
        &config,
        tessera_avatar::persona::VrmCamera::new(28.0, 0.25, 0.48, 0.0),
    )?
    .ok_or("debug avatar is missing")?;
    if let Ok(name) = std::env::var("TESSERA_AVATAR_DEBUG_MOTION")
        && !portrait.play_motion(&name)
    {
        return Err(format!("debug avatar has no motion named {name:?}").into());
    }
    // Sample a non-zero pose so a still dump proves the VRMA path is active.
    let sample_time = std::env::var("TESSERA_AVATAR_DEBUG_TIME")
        .ok()
        .and_then(|value| value.parse::<f32>().ok())
        .unwrap_or(1.0);
    portrait.advance(sample_time)?;
    device.wait_idle();
    println!("debug avatar loaded: {:?}", portrait.kind());
    println!("debug motions: {:#?}", portrait.motions());
    println!("debug motion: {:?}", portrait.current_motion());
    println!("debug sample time: {sample_time:.3}s");
    if let Some(path) = std::env::var_os("TESSERA_AVATAR_DEBUG_DUMP") {
        println!("debug portrait written to {path:?}");
    }
    Ok(())
}
