//! Editable, persistent scenario profiles. Only the resolved policy crosses
//! the coordinator boundary. No named profile has privileged behavior.
use crate::settings::IdleSettings;

#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerProfile {
    pub name: String,
    pub plugged_in: IdleSettings,
    pub battery: IdleSettings,
}

impl PowerProfile {
    pub fn policy(&self, on_battery: bool) -> IdleSettings {
        if on_battery {
            self.battery
        } else {
            self.plugged_in
        }
    }

    pub fn recommended() -> Self {
        Self {
            name: "recommended".into(),
            plugged_in: IdleSettings::default(),
            battery: IdleSettings {
                dim_after_seconds: 120,
                lock_after_seconds: 300,
                off_after_lock_seconds: 15,
                dim_percent: 20,
                ..Default::default()
            },
        }
    }
}

#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerProfiles {
    pub active: String,
    pub profiles: Vec<PowerProfile>,
}

impl Default for PowerProfiles {
    fn default() -> Self {
        let recommended = PowerProfile::recommended();
        let mut saver = recommended.clone();
        saver.name = "energy-saver".into();
        saver.plugged_in.suspend_after_seconds = 3600;
        saver.battery.suspend_after_seconds = 900;
        Self {
            active: recommended.name.clone(),
            profiles: vec![recommended, saver],
        }
    }
}

impl PowerProfiles {
    pub const LIMIT: usize = 32;

    pub fn status(&self, name: &str, on_battery: bool, nested: bool) -> PowerStatus {
        PowerStatus {
            name: name.into(),
            available: self.profiles.iter().map(|p| p.name.clone()).collect(),
            policy: self
                .find(name)
                .or_else(|| self.profiles.first())
                .map(|p| p.policy(on_battery).effective(nested))
                .unwrap_or_default(),
        }
    }

    pub fn find(&self, name: &str) -> Option<&PowerProfile> {
        self.profiles.iter().find(|p| p.name == name)
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.profiles.len() > Self::LIMIT || self.find(&self.active).is_none() {
            return Err("select an existing power profile (at most 32 profiles)");
        }
        for (index, p) in self.profiles.iter().enumerate() {
            if !valid_name(&p.name)
                || self.profiles[..index]
                    .iter()
                    .any(|other| other.name == p.name)
            {
                return Err("power profile names must be unique, trimmed and 1–40 characters long");
            }
            p.plugged_in.validate()?;
            p.battery.validate()?;
        }
        Ok(())
    }
}

pub fn valid_name(name: &str) -> bool {
    name.trim() == name
        && !name.is_empty()
        && name.chars().count() <= 40
        && !name.chars().any(char::is_control)
}

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PowerStatus {
    pub name: String,
    pub available: Vec<String>,
    pub policy: IdleSettings,
}

impl IdleSettings {
    /// Resolve host ownership before handing a policy to the Wayland client.
    pub fn effective(mut self, nested: bool) -> Self {
        if !self.enabled || nested {
            self.dim_after_seconds = 0;
            self.off_after_lock_seconds = 0;
            self.suspend_after_seconds = 0;
        }
        if !self.enabled {
            self.lock_after_seconds = 0;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_sources_keep_work_running_by_default() {
        let profiles = PowerProfiles::default();
        profiles.validate().unwrap();
        let p = profiles.find(&profiles.active).unwrap();
        for (battery, dim, lock, off, level) in
            [(false, 300, 600, 30, 30), (true, 120, 300, 15, 20)]
        {
            let s = p.policy(battery);
            assert_eq!(
                (
                    s.dim_after_seconds,
                    s.lock_after_seconds,
                    s.off_after_lock_seconds,
                    s.dim_percent,
                    s.suspend_after_seconds
                ),
                (dim, lock, off, level, 0)
            );
        }
    }
    #[test]
    fn validates_inactive_profiles_and_references() {
        let mut p = PowerProfiles::default();
        p.profiles[1].battery.lock_after_seconds = 0;
        assert!(p.validate().is_err());
        p.profiles[1] = p.profiles[0].clone();
        assert!(p.validate().is_err());
        p.profiles.pop();
        p.active.clear();
        assert!(p.validate().is_err());
    }
}
