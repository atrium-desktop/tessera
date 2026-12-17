//! Account names are presentation data. This page never changes login accounts.
use crate::kit::{self, Panel, PortraitChange};
use crate::module::{
    ApplyPolicy, Kit, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, PageTint,
    SettingsModule,
};
use optics_ui::{Frame, TextBuf};
use tessera_design::icons::Glyph;
use tessera_desktop::settings::SettingsSnapshot;
use tessera_i18n::Message;

pub(crate) struct UsersModule {
    current: String,
    others: Vec<String>,
    photo: TextBuf,
}

impl UsersModule {
    pub(crate) fn new(current: String, others: Vec<String>) -> Self {
        Self {
            current,
            others,
            photo: TextBuf::new(4096, ""),
        }
    }
}

impl SettingsModule for UsersModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: ModuleId::new("users"),
            title: Message::UserAccounts,
            summary: Message::UserAccountsDescription,
            icon: Glyph::Users.id(),
            tint: PageTint::Orange,
            category: ModuleCategory::System,
            keywords: &[
                "accounts", "avatar", "portrait", "photo", "vrm", "头像", "形象",
            ],
            apply_policy: ApplyPolicy::Local,
        }
    }
    fn update_settings(&mut self, _: &SettingsSnapshot) {}
    fn render(&mut self, f: &mut Frame, k: &Kit, _: &mut ModuleEvents) {
        use Message::*;
        if let Some(editor) = k.editor {
            editor.borrow_mut().render(f, k);
            return;
        }
        let i = k.i18n();
        k.group(f, "current-user", Some(i.text(AccountCurrent)), None, |g| {
            let label = if self.current.is_empty() {
                i.text(AccountCurrent)
            } else {
                &self.current
            };
            let (node, clicked) = g.canvas(AvatarEdit, 112.);
            let pending = matches!(k.portrait_status, Some(AccountChoosing | AccountLoading));
            let mut change = None;
            let choose = i.text(AccountChoose);
            let w = k.scaled(160.);
            if g.row(label, None, true, w, |f, k| {
                kit::button(f, k, choose, true, pending)
            }) {
                change = Some(PortraitChange::Photo(None));
            }
            if k.portrait_status == Some(AccountFailed) {
                g.field(
                    "avatar-path",
                    i.text(AccountPhoto),
                    Some(i.text(AccountPhotoHint)),
                    &mut self.photo,
                    Some("/…/photo.png"),
                );
                let path = self.photo.as_str();
                if g.custom(|f, k| {
                    kit::button(f, k, i.text(AccountUsePhoto), false, path.trim().is_empty())
                }) {
                    change = Some(PortraitChange::Photo(Some(path.trim().into())));
                }
            }
            if g.row(i.text(AccountVrm), None, true, w, |f, k| {
                kit::button(f, k, i.text(AvatarEdit), false, pending)
            }) || (clicked && !pending)
            {
                k.panel.set(Some((node, Panel::Editor(None))));
                return;
            }
            if g.custom(|f, k| kit::button(f, k, i.text(AccountDefault), false, pending)) {
                change = Some(PortraitChange::Automatic);
            }
            if let Some(status) = k.portrait_status {
                g.note(None, i.text(status));
            }
            k.panel.set(Some((node, Panel::Portrait(change))));
        });
        if !self.others.is_empty() {
            k.group(f, "other-users", Some(i.text(AccountOthers)), None, |g| {
                for name in &self.others {
                    g.custom(|f, k| k.prose(f, name, k.body_size(), k.palette.text, k.width - 40.));
                }
            });
        }
    }
}
