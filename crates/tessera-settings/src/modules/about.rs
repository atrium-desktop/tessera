use crate::app::device::Device;
use crate::module::{
    ApplyPolicy, Kit, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, PageTint,
    SettingsModule,
};
use optics_ui::Frame;
use tessera_design::icons::Glyph;
use tessera_desktop::settings::SettingsSnapshot;
use tessera_i18n::Message;

pub(crate) struct AboutModule(pub Device);

impl SettingsModule for AboutModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: ModuleId::new("about"),
            title: Message::AboutDevice,
            summary: Message::AboutDescription,
            icon: Glyph::Monitor.id(),
            tint: PageTint::Graphite,
            category: ModuleCategory::System,
            keywords: &[
                "hardware", "system", "computer", "device", "model", "cpu", "memory", "kernel",
                "设备", "硬件", "系统", "内存",
            ],
            apply_policy: ApplyPolicy::Local,
        }
    }
    fn update_settings(&mut self, _: &SettingsSnapshot) {}
    fn render(&mut self, f: &mut Frame, kit: &Kit, _out: &mut ModuleEvents) {
        let d = &self.0;
        let i = kit.i18n();
        kit.group(f, "device", None, None, |g| {
            let title = if d.model.is_empty() {
                i.text(Message::UnknownDevice)
            } else {
                &d.model
            };
            g.device_header(d.family, title, &d.vendor);
        });
        for (id, title, rows) in [
            (
                "hardware",
                Message::SettingsCategoryHardware,
                [(Message::Processor, &d.cpu), (Message::Memory, &d.memory)],
            ),
            (
                "system",
                Message::SettingsCategorySystem,
                [
                    (Message::OperatingSystem, &d.os),
                    (Message::KernelVersion, &d.kernel),
                ],
            ),
        ] {
            kit.group(f, id, Some(i.text(title)), None, |g| {
                for (label, value) in rows {
                    let text = if value.is_empty() {
                        i.text(Message::Unavailable)
                    } else {
                        value
                    };
                    g.value(i.text(label), None, text);
                }
            });
        }
    }
}
