//! Privacy settings: audit and revoke persisted ScreenCast permissions
//! owned by `xdg-desktop-portal-atrium` (ADR-0328).

use crate::app::privacy::{PortalPrivacyBackend, PrivacyBackend, ScreenCastGrant};
use crate::kit;
use crate::module::{
    ApplyPolicy, Kit, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, PageTint,
    SettingsModule,
};
use optics_ui::Frame;
use tessera_design::icons::Glyph;
use tessera_desktop::settings::SettingsSnapshot;
use tessera_i18n::Message;

pub(crate) struct PrivacyModule {
    backend: Box<dyn PrivacyBackend>,
    grants: Vec<ScreenCastGrant>,
    unavailable: bool,
}

impl PrivacyModule {
    /// Construct with the live portal D-Bus backend, loaded once on startup.
    pub(crate) fn live() -> Self {
        let mut module = Self {
            backend: Box::new(PortalPrivacyBackend::default()),
            grants: Vec::new(),
            unavailable: false,
        };
        module.refresh();
        module
    }

    /// Construct with an empty offline backend (for previews and unit tests).
    pub(crate) fn empty() -> Self {
        struct EmptyBackend;
        impl PrivacyBackend for EmptyBackend {
            fn list(&mut self) -> Result<Vec<ScreenCastGrant>, ()> {
                Ok(Vec::new())
            }
            fn revoke(&mut self, _grant_id: &str) -> Result<bool, ()> {
                Ok(false)
            }
            fn revoke_all(&mut self) -> Result<u32, ()> {
                Ok(0)
            }
        }
        Self {
            backend: Box::new(EmptyBackend),
            grants: Vec::new(),
            unavailable: false,
        }
    }

    #[cfg(test)]
    fn with_backend(backend: Box<dyn PrivacyBackend>) -> Self {
        let mut module = Self {
            backend,
            grants: Vec::new(),
            unavailable: false,
        };
        module.refresh();
        module
    }

    fn refresh(&mut self) {
        match self.backend.list() {
            Ok(grants) => {
                self.grants = grants;
                self.unavailable = false;
            }
            Err(()) => {
                self.grants.clear();
                self.unavailable = true;
            }
        }
    }

    fn revoke(&mut self, grant_id: &str) {
        if self.backend.revoke(grant_id).is_ok() {
            self.refresh();
        } else {
            self.unavailable = true;
        }
    }

    fn revoke_all(&mut self) {
        if self.backend.revoke_all().is_ok() {
            self.refresh();
        } else {
            self.unavailable = true;
        }
    }
}

impl SettingsModule for PrivacyModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: ModuleId::new("privacy"),
            title: Message::Privacy,
            summary: Message::PrivacyDescription,
            icon: Glyph::Shield.id(),
            tint: PageTint::Blue,
            category: ModuleCategory::System,
            keywords: &[
                "privacy",
                "permissions",
                "screencast",
                "screen",
                "recording",
                "share",
                "revoke",
                "隐私",
                "权限",
                "录屏",
                "撤销",
            ],
            apply_policy: ApplyPolicy::Local,
        }
    }

    fn update_settings(&mut self, _: &SettingsSnapshot) {}

    fn render(&mut self, f: &mut Frame, k: &Kit, _out: &mut ModuleEvents) {
        use Message::*;
        let i = k.i18n();
        let button_w = k.scaled(112.);
        let mut revoke_id: Option<String> = None;
        let mut do_revoke_all = false;
        let mut do_refresh = false;

        k.group(
            f,
            "screencast-permissions",
            Some(i.text(PrivacyScreencastSection)),
            Some(i.text(PrivacyScreencastHint)),
            |g| {
                if self.unavailable {
                    g.note(None, i.text(PrivacyScreencastUnavailable));
                } else if self.grants.is_empty() {
                    g.note(None, i.text(PrivacyScreencastEmpty));
                } else {
                    for grant in &self.grants {
                        let subtitle = if grant.active_sessions > 0 {
                            format!(
                                "{} · {}",
                                grant.target_label,
                                i.text(PrivacyScreencastActive)
                            )
                        } else {
                            grant.target_label.clone()
                        };
                        let label = if grant.app_id.is_empty() {
                            grant.source_type.as_str()
                        } else {
                            grant.app_id.as_str()
                        };
                        if g.row(label, Some(subtitle.as_str()), true, button_w, |f, k| {
                            kit::button(f, k, i.text(PrivacyRevoke), false, false)
                        }) {
                            revoke_id = Some(grant.grant_id.clone());
                        }
                    }
                }

                if g.custom(|f, k| kit::button(f, k, i.text(PrivacyRefresh), false, false)) {
                    do_refresh = true;
                }
                if !self.grants.is_empty()
                    && g.custom(|f, k| kit::button(f, k, i.text(PrivacyRevokeAll), false, false))
                {
                    do_revoke_all = true;
                }
            },
        );

        if let Some(id) = revoke_id {
            self.revoke(&id);
        } else if do_revoke_all {
            self.revoke_all();
        } else if do_refresh {
            self.refresh();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeBackend {
        grants: Vec<ScreenCastGrant>,
    }

    impl PrivacyBackend for FakeBackend {
        fn list(&mut self) -> Result<Vec<ScreenCastGrant>, ()> {
            Ok(self.grants.clone())
        }
        fn revoke(&mut self, grant_id: &str) -> Result<bool, ()> {
            let before = self.grants.len();
            self.grants.retain(|g| g.grant_id != grant_id);
            Ok(self.grants.len() != before)
        }
        fn revoke_all(&mut self) -> Result<u32, ()> {
            let count = self.grants.len() as u32;
            self.grants.clear();
            Ok(count)
        }
    }

    #[test]
    fn privacy_module_lists_and_revokes_grants() {
        let backend = FakeBackend {
            grants: vec![
                ScreenCastGrant {
                    grant_id: "g1".into(),
                    app_id: "com.obsproject.Studio".into(),
                    source_type: "output".into(),
                    target_label: "DP-1".into(),
                    created_at: 1,
                    last_used_at: 2,
                    active_sessions: 1,
                },
                ScreenCastGrant {
                    grant_id: "g2".into(),
                    app_id: "com.obsproject.Studio".into(),
                    source_type: "workspace".into(),
                    target_label: "DP-1 · Stream".into(),
                    created_at: 1,
                    last_used_at: 2,
                    active_sessions: 0,
                },
            ],
        };
        let mut module = PrivacyModule::with_backend(Box::new(backend));
        assert_eq!(module.grants.len(), 2);
        assert!(!module.unavailable);

        module.revoke("g1");
        assert_eq!(module.grants.len(), 1);
        assert_eq!(module.grants[0].grant_id, "g2");

        module.revoke_all();
        assert!(module.grants.is_empty());
    }
}
