//! Read the local machine once at startup. Serial numbers and UUIDs are not needed.
use std::fs;
use tessera_design::device::Family;

#[derive(Default)]
pub(crate) struct Device {
    pub family: Family,
    pub model: String,
    pub vendor: String,
    pub cpu: String,
    pub memory: String,
    pub os: String,
    pub kernel: String,
}

fn clean(value: &str) -> &str {
    let value = value.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    match value.to_ascii_lowercase().as_str() {
        "none"
        | "unknown"
        | "not specified"
        | "default string"
        | "system product name"
        | "system manufacturer"
        | "system family"
        | "system version"
        | "not available"
        | "n/a"
        | "to be filled by oem"
        | "to be filled by o.e.m."
        | "not applicable" => "",
        _ => value,
    }
}

mod classify;
use classify::classify;

impl Device {
    pub fn detect() -> Self {
        Self::from_files(|path| fs::read_to_string(path).unwrap_or_default())
    }

    fn from_files(read: impl Fn(&str) -> String) -> Self {
        let dmi = |key: &str| clean(&read(&format!("/sys/class/dmi/id/{key}"))).to_owned();
        let mut vendor = dmi("sys_vendor");
        let mut name = dmi("product_name");
        let version = dmi("product_version");
        let series = dmi("product_family");
        if name.is_empty() {
            name = clean(&read("/proc/device-tree/model")).to_owned();
        }
        if vendor.is_empty() && name.starts_with("Apple ") {
            vendor = "Apple".into()
        }
        let family = classify(
            &vendor,
            &name,
            &version,
            &series,
            dmi("chassis_type").parse().unwrap_or(0),
        );
        let lower_version = version.to_ascii_lowercase();
        let model = if (vendor.eq_ignore_ascii_case("lenovo") || vendor == "联想")
            && !version.is_empty()
            && [
                "think",
                "ideapad",
                "legion",
                "yoga",
                "loq",
                "xiaoxin",
                "ideacentre",
            ]
            .iter()
            .any(|prefix| lower_version.starts_with(prefix))
        {
            version
        } else if !name.is_empty() {
            name
        } else {
            series
        };
        let cpuinfo = read("/proc/cpuinfo");
        let cpu = cpuinfo
            .lines()
            .filter_map(|l| l.split_once(':'))
            .filter(|(_, v)| !v.trim().is_empty())
            .find(|(k, _)| {
                matches!(
                    k.trim(),
                    "model name" | "Hardware" | "cpu model" | "Processor"
                )
            })
            .map(|(_, v)| v.trim().to_owned())
            .unwrap_or_default();
        let memory = read("/proc/meminfo")
            .lines()
            .find_map(|l| {
                let mut fields = l.strip_prefix("MemTotal:")?.split_whitespace();
                let amount = fields.next()?.parse::<u64>().ok()?;
                (amount > 0 && fields.next() == Some("kB")).then_some(amount)
            })
            .map(|kb| format!("{:.1} GiB", kb as f64 / 1048576.))
            .unwrap_or_default();
        let mut release = read("/etc/os-release");
        if release.is_empty() {
            release = read("/usr/lib/os-release");
        }
        let field = |key: &str| {
            release.lines().find_map(|line| {
                let raw = line.trim().strip_prefix(key)?.trim();
                let value = raw
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .or_else(|| raw.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                    .unwrap_or(raw);
                (!value.is_empty()).then_some(value)
            })
        };
        let os = field("PRETTY_NAME=")
            .or_else(|| field("NAME="))
            .unwrap_or("")
            .to_owned();
        Self {
            family,
            model,
            vendor,
            cpu,
            memory,
            os,
            kernel: read("/proc/sys/kernel/osrelease").trim().to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_dmi_and_alternate_linux_files() {
        let d = Device::from_files(|path| {
            match path {
                "/sys/class/dmi/id/product_name" => "System Product Name",
                "/proc/device-tree/model" => "Apple Mac Studio\0",
                "/usr/lib/os-release" => "NAME=Linux\nPRETTY_NAME='Linux Example'\n",
                "/proc/meminfo" => "MemTotal: 16777216 kB\n",
                "/proc/cpuinfo" => "processor: 0\nHardware: Test CPU",
                _ => "",
            }
            .to_owned()
        });
        assert_eq!(d.family, Family::MacStudio);
        assert_eq!(d.model, "Apple Mac Studio");
        assert_eq!(d.os, "Linux Example");
        assert_eq!(d.memory, "16.0 GiB");
        assert_eq!(d.cpu, "Test CPU");
        let missing = Device::from_files(|_| String::new());
        assert_eq!(missing.family, Family::Unknown);
        assert!(missing.model.is_empty() && missing.memory.is_empty() && missing.os.is_empty());
    }

    #[test]
    fn model_and_chassis_fallbacks() {
        use Family::*;
        assert_eq!(
            classify("LENOVO", "21RU0000CD", "ThinkPad T14p Gen 3", "", 10),
            ThinkPad
        );
        for (name, chassis, expected) in [
            ("Apple Mac Studio", 0, MacStudio),
            ("Mac13,2", 0, MacStudio),
            ("Macmini9,1", 0, MacMini),
            ("MacBookPro18,1", 0, MacBook),
            ("iMac20,1", 13, AllInOne),
            ("OptiPlex 7090", 3, OptiPlex),
            ("HP EliteDesk", 3, EliteDesk),
            ("ThinkCentre M90", 3, ThinkCentre),
            ("XPS 13", 10, Xps),
            ("XPS 8950", 3, Desktop),
            ("Framework Laptop 13", 10, Framework),
            ("", 10, Notebook),
            ("", 3, Desktop),
            ("", 0, Unknown),
        ] {
            assert_eq!(classify("", name, "", "", chassis), expected);
        }
        assert_eq!(clean("To Be Filled By O.E.M."), "");
    }

    #[test]
    fn regional_names_and_ambiguous_product_lines() {
        use Family::*;
        for (vendor, name, chassis, expected) in [
            ("HUAWEI", "MagicBook 14", 10, MagicBook),
            ("Tracer", "Workstation", 3, Desktop),
            ("ASUSTeK", "ROG STRIX B650-A GAMING WIFI", 3, Desktop),
            ("ASUSTeK", "TUF GAMING B550", 3, Desktop),
            ("", "Mac13,10", 0, Unknown),
            ("", "MacBookAir10,1", 0, MacBook),
            ("", "Miniature", 0, Unknown),
            ("", "ThinkBooklet", 0, Unknown),
            ("", "HP EliteDesk 800 Mini", 3, MiniPc),
            ("", "Mate-Station   X", 0, MateStationX),
            ("HUAWEI", "MACH-WX9", 10, MateBook),
            ("华为", "MateStation S", 3, MateStation),
            ("华为", "MateStation X", 0, MateStationX),
            ("HONOR", "MagicBook Pro", 10, MagicBook),
            ("荣耀", "FRI-F56", 10, MagicBook),
            ("TIMI", "TM1905", 10, MiBook),
            ("小米", "Redmi Book Pro 14", 0, MiBook),
            ("小米", "Redmi G Pro", 10, GamingBook),
            ("Xiaomi", "Xiaomi Mini PC", 3, MiMini),
            ("联想", "ThinkBook 14+", 10, ThinkBook),
            ("Lenovo", "YOGA Pro 9", 10, Yoga),
            ("联想", "小新 Pro 16", 10, IdeaPad),
            ("联想", "小新一体机", 13, LenovoAio),
            ("联想", "拯救者 Y9000P", 10, Legion),
            ("联想", "拯救者刃 7000", 0, GamingTower),
            ("联想", "启天 M450", 3, LenovoTower),
            ("Lenovo", "ThinkCentre M90q Tiny", 3, ThinkTiny),
            ("Lenovo", "ThinkCentre M75q Gen 2", 3, ThinkTiny),
            ("Lenovo", "ThinkCentre M90z", 13, LenovoAio),
            ("机械革命", "蛟龙 16", 10, GamingBook),
            ("MECHREVO", "无界 14", 10, SlimBook),
            ("雷神", "ZERO 16", 10, GamingBook),
            ("神舟", "战神 Z8", 10, GamingBook),
            ("清华同方", "超越", 3, OfficeTower),
            ("长城", "世恒", 3, OfficeTower),
            ("攀升", "游戏主机", 3, GamingTower),
            ("铭凡", "UM790 Pro", 3, Minisforum),
            ("Beelink", "SER8", 3, Beelink),
            ("GMKtec", "NucBox K8", 3, Gmktec),
            ("Intel", "NUC11PAHi7", 3, Nuc),
            ("ASUSTeK", "ROG Zephyrus G14", 10, Rog),
            ("ASUSTeK", "ROG STRIX B650-A", 0, Unknown),
            ("ASUSTeK", "ZenBook UX", 10, AsusBook),
            ("Dell", "OptiPlex 7010 Micro", 3, MiniPc),
            ("Dell", "OptiPlex 7410 AIO", 3, DellAio),
            ("Dell", "Precision 5680", 10, DellBook),
            ("Dell", "Precision 3660 Tower", 7, DellTower),
            ("Alienware", "Aurora R16", 3, Aurora),
            ("HP", "EliteBook 840", 10, HpBook),
            ("HP", "Pavilion", 3, HpTower),
            ("HP", "Pavilion", 13, HpAio),
            ("Microsoft", "Surface Laptop 5", 10, Surface),
            ("Acer", "Predator Helios", 10, GamingBook),
            ("LG", "LG gram", 10, SlimBook),
            ("HUAWEI", "", 0, Unknown),
            ("Lenovo", "", 0, Unknown),
            ("", "", 35, MiniPc),
            ("", "", 13, AllInOne),
        ] {
            assert_eq!(
                classify(vendor, name, "", "", chassis),
                expected,
                "{vendor} / {name}"
            );
        }
        assert_eq!(
            classify("LENOVO", "82XX", "1.0", "IdeaPad Slim 5", 10),
            IdeaPad
        );
    }
}
