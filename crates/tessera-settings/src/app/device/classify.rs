//! Classify firmware data without guessing a model from a motherboard vendor.
//! Names and DMI chassis types are hints. Match the most specific form first.
use tessera_design::device::Family::{self, *};

fn normalize(text: &str) -> String {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != ',')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

// Latin product names may be followed by a generation (ThinkPad13,
// MacBookPro18,1). A vendor name must not match inside another word.
fn matches_alias(text: &str, alias: &str) -> bool {
    text.match_indices(alias).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + alias.len()..].chars().next();
        (!alias.starts_with(|c: char| c.is_ascii_alphabetic())
            || !before.is_some_and(|c| c.is_ascii_alphanumeric()))
            && (!alias.ends_with(|c: char| c.is_ascii_digit())
                || !after.is_some_and(|c| c.is_ascii_digit()))
            && (!alias.ends_with(|c: char| c.is_ascii_alphabetic())
                || !after.is_some_and(|c| c.is_ascii_alphabetic()))
    })
}

struct Identity {
    vendor: String,
    model: String,
    chassis: u8,
}

pub(super) fn classify(
    vendor: &str,
    name: &str,
    version: &str,
    series: &str,
    chassis: u8,
) -> Family {
    let id = Identity {
        vendor: normalize(vendor),
        model: normalize(&format!("{name} {version} {series}")),
        chassis,
    };
    id.select()
}

impl Identity {
    fn has(&self, aliases: &[&str]) -> bool {
        aliases.iter().any(|a| matches_alias(&self.model, a))
    }
    fn maker(&self, aliases: &[&str]) -> bool {
        aliases.iter().any(|a| matches_alias(&self.vendor, a)) || self.has(aliases)
    }
    fn portable(&self) -> bool {
        matches!(self.chassis, 8..=10 | 14 | 31 | 32)
    }
    fn select(&self) -> Family {
        if self.has(&["macbook", "macbookpro", "macbookair"]) {
            return MacBook;
        }
        // Apple support 102231 and 102852 use shared MacX,Y identifiers.
        if self.has(&[
            "mac studio",
            "macstudio",
            "mac13,1",
            "mac13,2",
            "mac14,13",
            "mac14,14",
            "mac15,14",
            "mac16,9",
            "mac17,14",
            "mac17,15",
        ]) {
            return MacStudio;
        }
        if self.has(&[
            "macmini", "mac mini", "mac14,3", "mac14,12", "mac16,10", "mac16,11", "mac17,16",
            "mac18,5",
        ]) {
            return MacMini;
        }
        if self.has(&["imac", "imacpro"]) {
            return AllInOne;
        }
        if self.chassis == 13
            || self.has(&[
                "aio",
                "all in one",
                "一体机",
                "matestation x",
                "mate station x",
                "surface studio",
            ])
        {
            return self.all_in_one();
        }
        if !self.portable() {
            if let Some(mini) = self.mini() {
                return mini;
            }
            if let Some(tower) = self.tower() {
                return tower;
            }
        }
        self.notebook()
    }
    fn all_in_one(&self) -> Family {
        if self.maker(&["huawei", "华为", "matestation x", "mate station x"]) {
            MateStationX
        } else if self.maker(&["lenovo", "联想", "ideacentre", "thinkcentre", "yoga"]) {
            LenovoAio
        } else if self.maker(&["dell", "戴尔", "optiplex"]) {
            DellAio
        } else if self.maker(&["惠普", "hewlett", "hp"]) {
            HpAio
        } else {
            AllInOne
        }
    }
    fn mini(&self) -> Option<Family> {
        let minis = self.maker(&["minisforum", "铭凡"]);
        let bee = self.maker(&["beelink", "零刻"]);
        let gm = self.maker(&["gmktec", "极摩客"]);
        let nuc = self.model.split_whitespace().any(|w| {
            w == "nuc"
                || w.strip_prefix("nuc")
                    .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
        });
        let tiny = self.has(&["thinkcentre"])
            && self.model.split_whitespace().any(|w| {
                w.strip_prefix('m')
                    .and_then(|s| s.strip_suffix('q'))
                    .is_some_and(|s| s.parse::<u16>().is_ok())
            });
        let compact = matches!(self.chassis, 35 | 36)
            || tiny
            || nuc
            || self.has(&[
                "mini pc",
                "minipc",
                "迷你主机",
                "迷你电脑",
                "thinkcentre neo ultra",
                "小新 mini",
                "小新mini",
                "xiaomi mini",
                "小米迷你",
                "deskmini",
                "pro mini",
                "tiny",
            ])
            || (self.has(&["micro"]) && self.has(&["optiplex"]))
            || (self.has(&["mini"])
                && self.has(&[
                    "elitedesk",
                    "prodesk",
                    "thinkcentre",
                    "ideacentre",
                    "optiplex",
                ]))
            || ((minis || bee || gm)
                && !self.has(&[
                    "tower",
                    "塔式",
                    "台式整机",
                    "workstation",
                    "laptop",
                    "notebook",
                    "笔记本",
                ]));
        if !compact {
            return None;
        }
        Some(if minis {
            Minisforum
        } else if bee {
            Beelink
        } else if gm {
            Gmktec
        } else if self.maker(&["xiaomi", "小米"]) {
            MiMini
        } else if self.maker(&["lenovo", "联想", "thinkcentre"]) {
            ThinkTiny
        } else if nuc {
            Nuc
        } else {
            MiniPc
        })
    }
    fn tower(&self) -> Option<Family> {
        if self.has(&["matestation", "mate station"]) {
            return Some(MateStation);
        }
        if self.has(&["thinkcentre", "thinkstation"]) {
            return Some(ThinkCentre);
        }
        if self.has(&["optiplex"]) {
            return Some(OptiPlex);
        }
        if self.has(&["elitedesk", "prodesk", "z2 tower", "z4 g", "z6 g", "z8 g"]) {
            return Some(EliteDesk);
        }
        if self.has(&["启天", "扬天", "天逸", "ideacentre", "开天"])
            && !self.has(&["laptop", "notebook", "笔记本"])
        {
            return Some(LenovoTower);
        }
        if self.has(&[
            "同方超越",
            "tongfang chaoyue",
            "长城世恒",
            "长城嘉翔",
            "great wall shiheng",
            "方正商祺",
            "紫光 unis",
            "华硕破晓台式",
        ]) {
            return Some(OfficeTower);
        }
        let gaming = self.has(&[
            "拯救者刃",
            "legion t5",
            "legion t7",
            "legion tower",
            "omen 45l",
            "omen 40l",
            "omen 25l",
            "omen 30l",
            "rog gr",
            "rog strix g35",
            "rog strix g15dk",
            "rog strix g10",
            "predator orion",
            "msi trident",
            "微星海皇戟",
            "海景房",
        ]);
        let tower = matches!(self.chassis, 3..=7 | 15 | 16)
            || gaming
            || self.has(&[
                "desktop", "tower", "台式", "主机", "aurora", "macpro", "mac pro",
            ]);
        if !tower {
            return None;
        }
        // ROG STRIX and TUF Gaming are also motherboard labels. Do not infer
        // an assembled gaming PC from an ATX chassis plus a board name.
        Some(
            if self.maker(&["alienware", "外星人"]) || self.has(&["aurora"]) {
                Aurora
            } else if gaming
                || self.has(&[
                    "legion",
                    "拯救者",
                    "异能者",
                    "omen",
                    "暗影精灵",
                    "victus",
                    "光影精灵",
                    "predator",
                    "掠夺者",
                    "loq",
                    "hasee war",
                    "rog desktop",
                    "tuf gaming desktop",
                ])
                || self.maker(&[
                    "ipason",
                    "攀升",
                    "宁美国度",
                    "ningmei",
                    "雷霆世纪",
                    "machenike",
                    "机械师",
                    "mechrevo",
                    "机械革命",
                    "thunderobot",
                    "雷神",
                ])
            {
                GamingTower
            } else if self.maker(&["huawei", "华为"]) {
                MateStation
            } else if self.maker(&["lenovo", "联想"]) {
                LenovoTower
            } else if self.maker(&["dell", "戴尔", "precision", "vostro"]) {
                DellTower
            } else if self.maker(&["hp", "惠普", "hewlett"]) {
                HpTower
            } else if self.maker(&[
                "清华同方",
                "长城",
                "方正",
                "紫光",
                "great wall",
                "acer",
                "宏碁",
                "华硕商用",
                "expertcenter",
                "veriton",
            ]) {
                OfficeTower
            } else {
                Desktop
            },
        )
    }
    fn notebook(&self) -> Family {
        let laptop =
            self.portable() || self.has(&["laptop", "notebook", "笔记本", "游戏本", "轻薄本"]);
        // Prefer a named product over a vendor fallback. Honor machines can
        // report HUAWEI in sys_vendor, for instance.
        for &(family, names) in NOTEBOOKS {
            if self.has(names) {
                return family;
            }
        }
        if self.has(&["xps"])
            && (laptop || self.has(&["xps 13", "xps 14", "xps 15", "xps 16", "xps 17"]))
        {
            return Xps;
        }
        if !laptop {
            return Unknown;
        }
        if self.has(&["rog", "tuf gaming"]) {
            return Rog;
        }
        if self.has(&["inspiron", "vostro", "precision"]) {
            return DellBook;
        }
        if self.has(&[
            "游戏本",
            "omen",
            "victus",
            "光影精灵",
            "predator",
            "掠夺者",
            "blade 15",
            "猎刃",
            "雷影",
        ]) || self.maker(&["thunderobot", "雷神", "alienware", "外星人"])
        {
            return GamingBook;
        }
        if self.maker(&[
            "mechrevo",
            "机械革命",
            "machenike",
            "机械师",
            "hasee",
            "神舟",
        ]) {
            return SlimBook;
        }
        if self.maker(&["apple"]) {
            return MacBook;
        }
        if self.maker(&["honor", "荣耀"]) {
            return MagicBook;
        }
        if self.maker(&["huawei", "华为"]) {
            return MateBook;
        }
        if self.maker(&["xiaomi", "redmi", "timi", "小米", "红米"]) {
            return MiBook;
        }
        Notebook
    }
}

const NOTEBOOKS: &[(Family, &[&str])] = &[
    (ThinkPad, &["thinkpad", "think pad"]),
    (Framework, &["framework laptop"]),
    (MagicBook, &["magicbook", "magic book", "荣耀笔记本"]),
    (
        MateBook,
        &["matebook", "mate book", "擎云 g", "擎云 l", "华为笔记本"],
    ),
    (
        GamingBook,
        &[
            "redmi g",
            "猎人游戏本",
            "razer blade",
            "predator helios",
            "nitro 5",
            "暗影骑士",
            "msi katana",
            "msi raider",
            "msi stealth",
            "alienware m",
            "alienware x",
            "暗影精灵",
            "战神",
            "蛟龙",
            "极光 pro",
            "旷世",
            "翼龙",
            "zero 16",
        ],
    ),
    (
        MiBook,
        &[
            "redmibook",
            "redmi book",
            "xiaomi book",
            "xiaomi notebook",
            "mi notebook",
            "小米笔记本",
            "红米笔记本",
        ],
    ),
    (ThinkBook, &["thinkbook", "think book"]),
    (Legion, &["legion", "拯救者", "loq"]),
    (Yoga, &["yoga"]),
    (IdeaPad, &["ideapad", "idea pad", "小新", "xiaoxin"]),
    (Rog, &["zephyrus", "魔霸", "枪神", "天选", "幻14", "幻16"]),
    (
        HpBook,
        &[
            "elitebook",
            "probook",
            "zbook",
            "战66",
            "战99",
            "spectre",
            "envy x360",
        ],
    ),
    (DellBook, &["latitude", "灵越"]),
    (
        AsusBook,
        &[
            "zenbook",
            "vivobook",
            "expertbook",
            "灵耀",
            "无畏",
            "adolbook",
        ],
    ),
    (Surface, &["surface laptop", "surface book"]),
    (
        SlimBook,
        &[
            "swift go",
            "aspire 5",
            "travelmate",
            "lg gram",
            "galaxy book",
            "dynabook",
            "vaio",
            "lifebook",
            "非凡 go",
            "清华同方超锐",
            "无界",
            "code 01",
            "优雅",
        ],
    ),
];
