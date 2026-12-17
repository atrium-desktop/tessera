//! Generate labeled contact sheets using the production painter without Wayland.
//! cargo run -p tessera-settings --example device-gallery -- docs/dev/design/device
use optics_gfx::{Arena, Canvas, CanvasPassOptions, rgba};
use optics_ui::{Align, Input, Ui};
use tessera_design::device::Family::{self, *};
use tessera_image::RgbaImage;
use tessera_settings::app::paint_device;

struct Sheet {
    name: &'static str,
    columns: usize,
    cells: &'static [(Family, &'static str)],
}
const SHEETS: &[Sheet] = &[
    Sheet {
        name: "notebooks",
        columns: 4,
        cells: &[
            (MateBook, "华为 MateBook"),
            (MagicBook, "荣耀 MagicBook"),
            (MiBook, "小米 / Redmi Book"),
            (ThinkBook, "联想 ThinkBook"),
            (ThinkPad, "联想 ThinkPad"),
            (Yoga, "联想 YOGA"),
            (IdeaPad, "小新 / IdeaPad"),
            (Legion, "拯救者 / Legion"),
            (Rog, "华硕 ROG / 天选"),
            (GamingBook, "游戏本 · 机械革命等"),
            (SlimBook, "轻薄本 · 无界等"),
            (AsusBook, "华硕 Zenbook"),
            (DellBook, "戴尔 Latitude"),
            (Xps, "戴尔 XPS"),
            (HpBook, "惠普 EliteBook"),
            (Surface, "微软 Surface Laptop"),
            (MacBook, "Apple MacBook"),
            (Framework, "Framework Laptop"),
            (Notebook, "通用笔记本"),
            (Unknown, "设备类型未知"),
        ],
    },
    Sheet {
        name: "towers",
        columns: 4,
        cells: &[
            (MateStation, "华为 MateStation"),
            (LenovoTower, "联想 启天 / 天逸"),
            (ThinkCentre, "联想 ThinkCentre"),
            (OfficeTower, "商用主机 · 同方 / 长城等"),
            (GamingTower, "游戏主机 · 拯救者等"),
            (Aurora, "Alienware Aurora"),
            (DellTower, "戴尔 Precision Tower"),
            (OptiPlex, "戴尔 OptiPlex"),
            (HpTower, "惠普 Pavilion"),
            (EliteDesk, "惠普 EliteDesk"),
            (Desktop, "通用台式机"),
            (AllInOne, "通用一体机"),
        ],
    },
    Sheet {
        name: "compact",
        columns: 3,
        cells: &[
            (Minisforum, "铭凡 MINISFORUM"),
            (Beelink, "零刻 Beelink"),
            (Gmktec, "极摩客 GMKtec"),
            (MiMini, "小米迷你主机"),
            (ThinkTiny, "联想 ThinkCentre Tiny"),
            (Nuc, "NUC"),
            (MacStudio, "Apple Mac Studio"),
            (MacMini, "Apple Mac mini"),
            (MiniPc, "通用迷你主机"),
        ],
    },
    Sheet {
        name: "all-in-one",
        columns: 4,
        cells: &[
            (MateStationX, "华为 MateStation X"),
            (LenovoAio, "联想一体机"),
            (DellAio, "戴尔一体机"),
            (HpAio, "惠普一体机"),
        ],
    },
];

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn sheet_image(sheet: &Sheet, progress: f32) -> Result<RgbaImage> {
    const W: usize = 286;
    const H: usize = 296;
    let w = (W * sheet.columns) as u32;
    let h = (H * sheet.cells.len().div_ceil(sheet.columns)) as u32;
    let mut ui = Ui::headless()?;
    let mut canvas = Canvas::new_cpu(w, h, 1.)?;
    let input = Input::new((w as f32, h as f32), 0.);
    ui.frame(&input, |f| {
        f.column().gap(0.).show(|f| {
            for row in sheet.cells.chunks(sheet.columns) {
                f.row().gap(0.).show(|f| {
                    for (_, label) in row {
                        f.column()
                            .width(W as f32)
                            .height(H as f32)
                            .gap(0.)
                            .cross(Align::Center)
                            .show(|f| {
                                f.spacer(254.);
                                f.text(label).size(16.).show();
                            });
                    }
                });
            }
        });
    });
    let labels = ui.snapshot()?;
    let mut arena = Arena::with_capacity(8192)?;
    let session = canvas.begin_session(
        (),
        CanvasPassOptions {
            clear: Some(rgba(22, 24, 29, 255)),
            ..Default::default()
        },
    )?;
    for (index, &(family, _)) in sheet.cells.iter().enumerate() {
        let x = (index % sheet.columns * W) as f32;
        let y = (index / sheet.columns * H) as f32;
        session.fill_rect(x + 2., y + 2., 282., 292., rgba(39, 44, 55, 255));
        session.save();
        session.translate(x + 143., y + 127.);
        paint_device(&session, &mut arena, family, (282., 250.), progress, 0.)?;
        session.restore();
    }
    // SAFETY: the destination is the active CPU canvas for this session.
    unsafe {
        labels.submit(session.as_raw().cast())?;
    }
    session.end()?;
    let (_, _, stride, bytes) = canvas.read_pixels().ok_or("CPU readback failed")?;
    if stride != w * 4 {
        return Err("unexpected pixel stride".into());
    }
    RgbaImage::from_raw(w, h, bytes).ok_or_else(|| "invalid canvas dimensions".into())
}

fn main() -> Result<()> {
    let dir = std::path::PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("supply an output directory")?,
    );
    std::fs::create_dir_all(&dir)?;
    for sheet in SHEETS {
        sheet_image(sheet, 1.)?.save_png(dir.join(format!("{}.png", sheet.name)))?;
        if sheet.name == "notebooks" {
            sheet_image(sheet, 0.)?.save_png(dir.join("covers.png"))?;
        }
    }
    Ok(())
}

#[test]
fn each_family_has_one_caption() {
    let cells = SHEETS.iter().flat_map(|s| s.cells).collect::<Vec<_>>();
    assert_eq!(cells.len(), Family::ALL.len());
    for &family in Family::ALL {
        assert!(
            cells
                .iter()
                .any(|(f, label)| *f == family && !label.is_empty()),
            "{family:?}"
        );
    }
}
