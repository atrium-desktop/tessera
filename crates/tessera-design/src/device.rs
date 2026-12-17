//! Orthographic product illustrations. Coordinates are centered in a 460 × 450
//! view box. Each polygon is emitted in painter's order with an sRGB color.
mod cover;

// Keep the preview catalog and the rendering tests exhaustive as the set grows.
macro_rules! families {
    ($($family:ident),* $(,)?) => {
        #[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
        pub enum Family { $($family,)* #[default] Unknown }
        impl Family {
            pub const ALL: &'static [Self] = &[$(Self::$family,)* Self::Unknown];
            pub const fn id(self)->&'static str {
                match self {$(Self::$family=>stringify!($family),)* Self::Unknown=>"Unknown"}
            }
        }
    };
}
families! {
    ThinkPad,
    MacBook,
    Xps,
    Framework,
    MateBook,
    MagicBook,
    MiBook,
    ThinkBook,
    Yoga,
    IdeaPad,
    Legion,
    Rog,
    GamingBook,
    SlimBook,
    HpBook,
    DellBook,
    AsusBook,
    Surface,
    Notebook,
    MacStudio,
    Minisforum,
    Beelink,
    Gmktec,
    MiMini,
    ThinkTiny,
    Nuc,
    MiniPc,
    MacMini,
    MateStationX,
    LenovoAio,
    DellAio,
    HpAio,
    AllInOne,
    ThinkCentre,
    OptiPlex,
    EliteDesk,
    MateStation,
    LenovoTower,
    DellTower,
    HpTower,
    OfficeTower,
    GamingTower,
    Aurora,
    Desktop,
}

pub const VIEW_SIZE: (f32, f32) = (460., 450.);
type Point = (f32, f32);
type Paint<'a> = dyn FnMut(u32, &[Point]) + 'a;

#[derive(Clone, Copy)]
struct Plane {
    origin: Point,
    x: Point,
    y: Point,
}
impl Plane {
    fn at(self, x: f32, y: f32) -> Point {
        (
            self.origin.0 + self.x.0 * x + self.y.0 * y,
            self.origin.1 + self.x.1 * x + self.y.1 * y,
        )
    }
    fn poly<const N: usize>(self, p: &mut Paint, color: u32, points: [Point; N]) {
        p(color, &points.map(|(x, y)| self.at(x, y)));
    }
    fn rect(self, p: &mut Paint, color: u32, x: f32, y: f32, w: f32, h: f32) {
        self.poly(p, color, [(x, y), (x + w, y), (x + w, y + h), (x, y + h)]);
    }
    fn dot(self, p: &mut Paint, color: u32, x: f32, y: f32, r: f32) {
        self.poly::<24>(
            p,
            color,
            std::array::from_fn(|i| {
                let (s, c) = (std::f32::consts::TAU * i as f32 / 24.).sin_cos();
                (x + r * c, y + r * s)
            }),
        );
    }
}

impl Family {
    /// Opening fraction is linear in time. Drag is a horizontal offset in degrees.
    pub fn draw(self, progress: f32, drag: f32, mut paint: impl FnMut(u32, &[Point])) {
        let t = progress.clamp(0., 1.);
        let k = t * t * (3. - 2. * t);
        let (s, c) = (34. - 8. * k + drag)
            .clamp(-48., 48.)
            .to_radians()
            .sin_cos();
        let (h, v) = 34_f32.to_radians().sin_cos();
        let x = (c, s * h);
        let y = (-s, c * h);
        match self {
            Self::ThinkPad
            | Self::MacBook
            | Self::Xps
            | Self::Framework
            | Self::Notebook
            | Self::MateBook
            | Self::MagicBook
            | Self::MiBook
            | Self::ThinkBook
            | Self::Yoga
            | Self::IdeaPad
            | Self::Legion
            | Self::Rog
            | Self::GamingBook
            | Self::SlimBook
            | Self::HpBook
            | Self::DellBook
            | Self::AsusBook
            | Self::Surface => {
                let (a, b) = (108. * k).to_radians().sin_cos();
                let up = (s * b, v * a - c * h * b);
                let origin = (
                    s * (210. + 206. * b.min(0.)) / 2.,
                    (206. * up.1.max(0.) - 210. * c * h) / 2. - 4.,
                );
                let deck = Plane { origin, x, y };
                let lid = Plane { origin, x, y: up };
                notebook(self, deck, lid, &mut paint);
            }
            Self::MateStationX
            | Self::LenovoAio
            | Self::DellAio
            | Self::HpAio
            | Self::AllInOne
            | Self::Unknown => monitor(self, x, &mut paint),
            Self::Minisforum
            | Self::Beelink
            | Self::Gmktec
            | Self::MiMini
            | Self::ThinkTiny
            | Self::Nuc
            | Self::MiniPc => mini_pc(
                self,
                Plane {
                    origin: (0., 0.),
                    x,
                    y,
                },
                &mut paint,
            ),
            Self::MacStudio
            | Self::MacMini
            | Self::ThinkCentre
            | Self::OptiPlex
            | Self::EliteDesk
            | Self::MateStation
            | Self::LenovoTower
            | Self::DellTower
            | Self::HpTower
            | Self::OfficeTower
            | Self::GamingTower
            | Self::Aurora
            | Self::Desktop => desktop(
                self,
                Plane {
                    origin: (0., 0.),
                    x,
                    y,
                },
                &mut paint,
            ),
        }
    }
}

fn scenery(p: &mut Paint, f: Plane) {
    f.rect(p, 0xb1d5ec, -154., -196., 308., 184.);
    f.dot(p, 0xffbd8a, 72., -141., 30.);
    f.poly(
        p,
        0x7aa8ce,
        [
            (-154., -60.),
            (-67., -160.),
            (5., -98.),
            (43., -126.),
            (154., -67.),
            (154., -12.),
            (-154., -12.),
        ],
    );
    f.poly(
        p,
        0x4e78a7,
        [
            (-154., -122.),
            (-42., -69.),
            (21., -102.),
            (64., -79.),
            (154., -135.),
            (154., -12.),
            (-154., -12.),
        ],
    );
    f.poly(
        p,
        0x2b507f,
        [
            (-154., -52.),
            (-89., -96.),
            (10., -54.),
            (154., -88.),
            (154., -12.),
            (-154., -12.),
        ],
    );
    f.poly(
        p,
        0x182e51,
        [
            (-154., -69.),
            (-50., -34.),
            (75., -65.),
            (154., -38.),
            (154., -12.),
            (-154., -12.),
        ],
    );
}

fn notebook(family: Family, d: Plane, l: Plane, p: &mut Paint) {
    let think = family == Family::ThinkPad;
    let apple = family == Family::MacBook;
    use Family::*;
    let gaming = matches!(family, Legion | Rog | GamingBook);
    let accent = match family {
        Legion => 0x67cbff,
        Rog => 0xff405c,
        _ => 0xb48cff,
    };
    let metal = match family {
        MateBook => 0x9ca9ae,
        MagicBook => 0xb7c9df,
        MiBook => 0xc7cacf,
        ThinkBook => 0x91969f,
        Yoga => 0x799696,
        IdeaPad => 0x969eb1,
        Legion => 0x364659,
        Rog => 0x252735,
        GamingBook => 0x414055,
        SlimBook => 0x9aaebf,
        HpBook => 0xc8d1d9,
        DellBook => 0x717d91,
        AsusBook => 0x46536b,
        Surface => 0xb7c3b4,
        Family::ThinkPad => 0x393e48,
        Family::Xps => 0xe3e6ef,
        Family::Framework => 0xb6b9be,
        Family::MacBook => 0xa2a9b5,
        _ => 0x828c9e,
    };
    let mut lower = d;
    lower.origin.1 += if gaming { 16. } else { 10. };
    lower.rect(
        p,
        if think || gaming { 0x12161e } else { 0x727984 },
        -161.,
        0.,
        322.,
        210.,
    );
    p(
        if think || gaming { 0x161922 } else { 0x717b8b },
        &[
            d.at(-161., 210.),
            d.at(161., 210.),
            lower.at(161., 210.),
            lower.at(-161., 210.),
        ],
    );
    let side = if d.y.0 < 0. { 161. } else { -161. };
    p(
        if think || gaming { 0x20242c } else { 0x8b929e },
        &[
            d.at(side, 0.),
            d.at(side, 210.),
            lower.at(side, 210.),
            lower.at(side, 0.),
        ],
    );
    d.rect(p, metal, -161., 0., 322., 210.);
    d.rect(p, 0x14171e, -147., 19., 294., 114.);
    let rows: [&[u8]; 6] = [
        &[2; 16],
        &[2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 4],
        &[3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3],
        &[4, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 4],
        &[4, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 6],
        &[3, 2, 2, 2, 11, 2, 2, 2, 2, 2],
    ];
    let mut y = 22.;
    for (i, row) in rows.iter().enumerate() {
        let mut x = -144.;
        let step = if i == 0 { 13. } else { 19. };
        for (column, &units) in row.iter().enumerate() {
            let w = 290. * f32::from(units) / if i == 0 { 32. } else { 30. };
            d.rect(
                p,
                if gaming && matches!((i, column), (2, 2) | (3, 1..=3)) {
                    accent
                } else if family == Family::Xps {
                    0xd2d7df
                } else {
                    0x353a44
                },
                x,
                y,
                w - 2.,
                step - 2.,
            );
            x += w;
        }
        y += step;
    }
    if gaming {
        let strip = Plane {
            origin: d.at(-155., 210.),
            x: d.x,
            y: (0., 1.),
        };
        strip.rect(p, accent, 0., 6., 310., 3.);
        if family == Rog {
            d.poly(
                p,
                accent,
                [(110., 143.), (142., 143.), (112., 190.), (93., 190.)],
            );
        }
    }
    let pad = match family {
        MacBook | MateBook => 80.,
        MagicBook | MiBook | Yoga | Surface => 70.,
        _ => 56.,
    };
    d.rect(
        p,
        if think || gaming { 0x181b22 } else { 0x6c7481 },
        -pad,
        137.,
        pad * 2.,
        65.,
    );
    d.rect(
        p,
        if think || gaming { 0x30343d } else { metal },
        -pad + 1.5,
        138.5,
        pad * 2. - 3.,
        62.,
    );
    if think {
        d.dot(p, 0x191c23, 0., 89., 8.);
        d.dot(p, 0xff2541, 0., 88., 6.4);
        for x in [-55., 17.] {
            d.rect(p, 0x242832, x, 138., 38., 12.);
            d.rect(p, 0xef3044, x, 138., 38., 2.);
        }
        d.rect(p, 0x515761, -15., 138., 30., 12.);
        think_mark(p, d, 86., 194.);
    }
    match family {
        MateBook | HpBook | DellBook => {
            d.dot(p, 0x444c54, 134., 10., 5.);
            for x in [-154., 151.] {
                for i in 0..12 {
                    d.rect(p, 0x515865, x, 24. + i as f32 * 9., 3., 5.);
                }
            }
        }
        MagicBook => {
            for x in [-161., 157.] {
                d.rect(p, 0x457bd4, x, 0., 4., 210.);
            }
        }
        ThinkBook | IdeaPad => {
            d.rect(p, 0x343c4a, 132., 150., 13., 49.);
            d.rect(p, 0xb5c7d0, 136., 157., 4., 31.);
        }
        AsusBook => {
            for i in 1..4 {
                d.rect(p, 0x83aec5, -51. + i as f32 * 25., 145., 1.6, 48.);
                d.rect(p, 0x83aec5, -50., 137. + i as f32 * 15., 100., 1.6);
            }
        }
        _ => {}
    }
    if family == Family::Framework {
        d.dot(p, 0xffffff, 136., 9., 5.);
    }
    if family == Yoga {
        d.rect(p, 0x3b444b, -128., -3., 256., 9.);
    }
    for x in [-139., 107.] {
        d.rect(p, 0x17191f, x, -3., 32., 6.);
    }
    if l.x.0 * l.y.1 - l.x.1 * l.y.0 > 0. {
        l.rect(p, 0x11151b, -161., -207., 322., 207.);
        scenery(p, l);
        if gaming {
            l.rect(p, accent, -22., -8., 44., 3.);
        }
        if family == Surface {
            for x in [-8., 1.] {
                for y in [-10., -6.] {
                    l.rect(p, 0xc2cdd8, x, y, 7., 3.);
                }
            }
        }
        if apple {
            l.rect(p, 0x11151b, -22., -197., 44., 10.);
        }
        l.dot(p, 0x485164, 0., -201., 2.);
    } else {
        l.rect(p, metal, -162., -211., 324., 211.);
        let back = Plane {
            y: (-l.y.0, -l.y.1),
            ..l
        };
        cover::paint(family, p, back, metal, accent);
    }
}

// Small custom lettering on the palm rest and cover.
fn think_mark(p: &mut Paint, d: Plane, x: f32, y: f32) {
    let (s, c) = (-20_f32).to_radians().sin_cos();
    let f = Plane {
        origin: d.at(x, y),
        x: (d.x.0 * c + d.y.0 * s, d.x.1 * c + d.y.1 * s),
        y: (d.y.0 * c - d.x.0 * s, d.y.1 * c - d.x.1 * s),
    };
    let white = 0xe4e7ea;
    for x in [4., 11., 19., 23., 31., 40., 60.] {
        f.rect(p, white, x, -10., 2.5, 10.);
    }
    f.rect(p, white, 0., -14., 10., 2.5);
    for x in [4., 11., 31., 40., 60.] {
        f.rect(p, white, x, -14., 2.5, 5.);
    }
    for x in [11., 23., 40., 50., 54.] {
        let top = if x == 40. { -14. } else { -10. };
        f.rect(p, white, x, top, 7., 2.);
        f.rect(p, white, x + 5., top, 2., if x == 40. { 8. } else { 10. });
    }
    f.rect(p, white, 40., -8., 7., 2.);
    f.poly(
        p,
        white,
        [
            (32., -5.),
            (36., -10.),
            (39., -10.),
            (35., -5.),
            (39., 0.),
            (36., 0.),
        ],
    );
    for x in [49., 57.] {
        f.rect(p, white, x, -6., 2., 6.);
        f.rect(p, white, x, -2., 6., 2.);
    }
    f.dot(p, 0xff2541, 20., -13., 1.8);
}

fn apple_mark(p: &mut Paint, f: Plane, x: f32, y: f32, metal: u32) {
    for dx in [-8., 8.] {
        f.dot(p, 0x434851, x + dx, y, 14.);
        f.dot(p, 0x434851, x + dx * 0.8, y + 8., 11.);
    }
    f.dot(p, metal, x + 23., y - 5., 9.);
    f.poly(
        p,
        0x434851,
        [
            (x, y - 14.),
            (x + 3., y - 23.),
            (x + 13., y - 27.),
            (x + 9., y - 18.),
        ],
    );
}

fn monitor(family: Family, x: Point, p: &mut Paint) {
    let f = Plane {
        origin: (0., 76.),
        x,
        y: (0., 1.),
    };
    let metal = match family {
        Family::MateStationX => 0x8d969f,
        Family::LenovoAio => 0x515d73,
        Family::DellAio => 0xa1aeb9,
        Family::HpAio => 0xe2dfd8,
        Family::AllInOne => 0xc7d3dd,
        _ => 0x64748b,
    };
    f.poly(
        p,
        metal,
        [
            (-24., 0.),
            (24., 0.),
            (28., 50.),
            (62., 60.),
            (62., 67.),
            (-62., 67.),
            (-62., 60.),
            (-28., 50.),
        ],
    );
    f.rect(p, metal, -166., -208., 332., 222.);
    f.rect(p, 0x181b23, -163., -206., 326., 204.);
    scenery(p, f);
    if family == Family::MateStationX {
        f.rect(p, 0x303644, -166., -2., 332., 12.);
        f.rect(p, metal, -90., 52., 180., 16.);
    }
    if family == Family::LenovoAio {
        f.rect(p, metal, -12., -217., 24., 10.);
        f.dot(p, 0x0d121a, 0., -212., 3.);
    }
    if matches!(family, Family::DellAio | Family::HpAio) {
        for i in 0..36 {
            f.rect(p, 0x626f78, -145. + i as f32 * 8., 3., 4., 6.);
        }
    }
}

fn mini_pc(family: Family, mut top: Plane, p: &mut Paint) {
    use Family::*;
    let (metal, accent, h) = match family {
        Minisforum => (0x565d72, 0x57b7ff, 82.),
        Beelink => (0x87948e, 0xfb6348, 74.),
        Gmktec => (0x3f474d, 0x62d3b3, 93.),
        MiMini => (0xaaaeb5, 0xffffff, 65.),
        ThinkTiny => (0x343945, 0xf63647, 51.),
        Nuc => (0x384050, 0x65cafe, 96.),
        _ => (0x727f93, 0xa5c8fa, 76.),
    };
    let (w, d) = if family == ThinkTiny {
        (145., 95.)
    } else {
        (123., 114.)
    };
    top.origin.1 = -h / 2.;
    let front = Plane {
        origin: top.at(0., d),
        x: top.x,
        y: (0., 1.),
    };
    let side = Plane {
        origin: top.at(if top.y.0 < 0. { w } else { -w }, -d),
        x: top.y,
        y: (0., 1.),
    };
    side.rect(p, 0x303747, 0., 0., 2. * d, h);
    for i in 0..16 {
        side.rect(
            p,
            0x191e27,
            16. + i as f32 * (2. * d - 32.) / 16.,
            h * 0.24,
            5.,
            h * 0.55,
        );
    }
    front.rect(p, 0x414956, -w, 0., 2. * w, h);
    top.rect(p, metal, -w, -d, 2. * w, 2. * d);
    if matches!(family, Minisforum | Gmktec | ThinkTiny) {
        for i in 0..12 {
            top.rect(p, 0x232933, -w + 24., -d + 18. + i as f32 * 8., w * 1.2, 4.);
        }
    }
    if family == ThinkTiny {
        front.rect(p, accent, -w, 3., w * 2., 4.);
    }
    if family == Beelink {
        top.rect(p, 0x616e6e, -w, -d, w * 2., 24.);
    }
    for x in [-86., -48.] {
        front.rect(p, 0x141925, x, h / 2. - 6., 26., 13.);
        front.rect(p, 0x698bb2, x + 3., h / 2., 20., 4.);
    }
    front.dot(p, 0x131924, 9., h / 2., 7.);
    front.dot(p, accent, w - 33., h / 2., 13.);
    front.dot(p, 0x222936, w - 33., h / 2., 8.);
}

fn desktop(family: Family, mut top: Plane, p: &mut Paint) {
    let compact = matches!(family, Family::MacStudio | Family::MacMini);
    let (w, d, h) = if compact {
        (
            132.,
            126.,
            if family == Family::MacStudio {
                102.
            } else {
                52.
            },
        )
    } else {
        (82., 103., 225.)
    };
    top.origin.1 = -h / 2.;
    let front = Plane {
        origin: top.at(0., d),
        x: top.x,
        y: (0., 1.),
    };
    if compact {
        // Project the rounded top perimeter and extrude its visible edges.
        let rim: [Point; 36] = std::array::from_fn(|i| {
            let (s, c) =
                (std::f32::consts::FRAC_PI_2 * ((i / 9) as f32 + (i % 9) as f32 / 8.)).sin_cos();
            let cx = if matches!(i / 9, 0 | 3) {
                w - 24.
            } else {
                24. - w
            };
            let cy = if i / 9 < 2 { d - 24. } else { 24. - d };
            top.at(cx + 24. * c, cy + 24. * s)
        });
        // A continuous silhouette under the shaded faces prevents hairlines
        // between adjacent anti-aliased facets.
        let mut outline = [(0., 0.); 40];
        let mut count = 0;
        for (i, &a) in rim.iter().enumerate() {
            let prev = rim[(i + rim.len() - 1) % rim.len()];
            let next = rim[(i + 1) % rim.len()];
            let lower = (a.0, a.1 + h);
            outline[count] = if prev.0 > a.0 { lower } else { a };
            count += 1;
            if (prev.0 > a.0) != (a.0 > next.0) {
                outline[count] = if a.0 > next.0 { lower } else { a };
                count += 1;
            }
        }
        p(0xafb9c6, &outline[..count]);
        for i in [8, 17, 35] {
            let a = rim[i];
            let b = rim[(i + 1) % rim.len()];
            if b.0 < a.0 {
                let color = if i == 8 { 0xc3cbd5 } else { 0x929ba8 };
                p(color, &[a, b, (b.0, b.1 + h), (a.0, a.1 + h)]);
            }
        }
        p(0xe3e7ec, &rim);
    } else {
        let side = Plane {
            origin: top.at(if top.y.0 < 0. { w } else { -w }, -d),
            x: top.y,
            y: (0., 1.),
        };
        side.rect(p, 0x1b2029, 0., 0., 2. * d, h);
        front.rect(p, 0x343c49, -w, 0., 2. * w, h);
        top.rect(p, 0x515a69, -w, -d, 2. * w, 2. * d);
    }
    if compact {
        apple_mark(p, top, 0., 0., 0xe3e7ec);
        for x in [-76., -49.] {
            front.rect(p, 0x34373d, x, h / 2., 15., 5.);
        }
        front.dot(p, 0xffffff, 100., h / 2., 3.);
        if family == Family::MacStudio {
            front.rect(p, 0x34373d, 38., h / 2., 45., 3.);
        }
    } else {
        front.dot(p, 0x101620, 52., 25., 11.);
        front.dot(p, 0xcfe8fc, 52., 25., 4.);
        for x in [-57., -32.] {
            front.rect(p, 0x101620, x, 26., 17., 7.);
        }
        if family == Family::EliteDesk {
            front.rect(p, 0xcdd4de, -w, 48., w * 2., 12.);
        }
        if family == Family::ThinkCentre {
            front.rect(p, 0xe31e36, -w, 48., w * 2., 5.);
        }
        use Family::*;
        match family {
            Aurora | GamingTower => {
                let accent = if family == Aurora { 0x60ebff } else { 0xa786ff };
                for y in [91., 169.] {
                    front.dot(p, 0x131823, 0., y, 39.);
                    front.dot(p, accent, 0., y, 34.);
                    front.dot(p, 0x212639, 0., y, 29.);
                    front.dot(p, accent, 0., y, 8.);
                }
                if family == Aurora {
                    for x in [-65., 60.] {
                        front.rect(p, accent, x, 52., 5., 146.);
                    }
                }
                return;
            }
            MateStation | LenovoTower | DellTower | HpTower | OfficeTower => {
                let face = match family {
                    MateStation => 0x68727d,
                    LenovoTower => 0x3a424f,
                    DellTower => 0x485364,
                    HpTower => 0xb2baca,
                    _ => 0x565d69,
                };
                front.rect(p, face, -w, 50., w * 2., 175.);
                for i in 0..14 {
                    let x = -72. + i as f32 * 10.;
                    let y = if family == MateStation {
                        82. + (x + 70.) * 0.44
                    } else {
                        76.
                    };
                    front.rect(p, 0x242c36, x, y, 5., 210. - y);
                }
                if family == LenovoTower {
                    front.rect(p, 0xd62b39, -70., 54., 42., 8.);
                }
                if family == DellTower {
                    front.dot(p, 0x7b8ea2, 0., 135., 25.);
                    front.dot(p, face, 0., 135., 21.);
                }
                return;
            }
            _ => {}
        }
        for i in 0..15 {
            front.rect(p, 0x1a202a, -70., 70. + i as f32 * 9., 140., 5.);
        }
        if family == Family::OptiPlex {
            front.dot(p, 0x95a7bc, 0., 136., 26.);
            front.dot(p, 0x242d3c, 0., 136., 22.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Family, VIEW_SIZE};
    #[test]
    fn all_models_fit_during_rotation_and_opening() {
        for &family in Family::ALL {
            for frame in 0..=20 {
                for drag in [-74., -26., 0., 22.] {
                    let mut count = 0;
                    family.draw(frame as f32 / 20., drag, |_, points| {
                        count += 1;
                        for &(x, y) in points {
                            assert!(
                                x.abs() <= VIEW_SIZE.0 / 2. && y.abs() <= VIEW_SIZE.1 / 2.,
                                "{family:?} {frame} {drag} ({x},{y})"
                            );
                        }
                    });
                    assert!(count > 0);
                }
            }
        }
    }
}
