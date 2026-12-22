use super::{IdleSettings, PowerProfiles};

// The old absolute display deadline is meaningful only in the old schema.
// Convert once on input. The next Settings transaction writes profiles.
pub(super) fn read_profiles<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<PowerProfiles, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Legacy {
        enabled: Option<bool>,
        dim_after_seconds: Option<u32>,
        lock_after_seconds: Option<u32>,
        display_off_after_seconds: Option<u32>,
        suspend_after_seconds: Option<u32>,
        dim_percent: Option<u8>,
    }
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Input {
        Profiles(PowerProfiles),
        Legacy(Legacy),
    }
    let old = match <Input as serde::Deserialize>::deserialize(d)? {
        Input::Profiles(p) => return Ok(p),
        Input::Legacy(old) => old,
    };
    if old.enabled.is_none()
        && old.dim_after_seconds.is_none()
        && old.lock_after_seconds.is_none()
        && old.display_off_after_seconds.is_none()
        && old.suspend_after_seconds.is_none()
        && old.dim_percent.is_none()
    {
        return Ok(PowerProfiles::default());
    }
    let lock = old.lock_after_seconds.unwrap_or(600);
    let off = old.display_off_after_seconds.unwrap_or(660);
    if off != 0 && (lock == 0 || off <= lock || off > IdleSettings::MAX_TIMEOUT_SECONDS) {
        return Err(serde::de::Error::custom(
            "legacy display timeout must follow automatic lock",
        ));
    }
    let policy = IdleSettings {
        enabled: old.enabled.unwrap_or(true),
        dim_after_seconds: old.dim_after_seconds.unwrap_or(300),
        lock_after_seconds: lock,
        off_after_lock_seconds: off.saturating_sub(lock),
        suspend_after_seconds: old.suspend_after_seconds.unwrap_or(1800),
        dim_percent: old.dim_percent.unwrap_or(30),
    };
    let mut profiles = PowerProfiles {
        active: "imported".into(),
        ..Default::default()
    };
    profiles
        .profiles
        .push(tessera_desktop::power::PowerProfile {
            name: profiles.active.clone(),
            plugged_in: policy,
            battery: policy,
        });
    Ok(profiles)
}
