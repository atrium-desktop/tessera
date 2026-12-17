//! Resolve local account presentation data once at startup.
use crate::modules::UsersModule;

pub(super) fn local() -> UsersModule {
    // SAFETY: geteuid takes no arguments and returns the effective uid.
    let uid = unsafe { libc::geteuid() };
    let current = tessera_avatar::persona::Profile::current()
        .map(|p| display_name(&p.username, &p.display_name))
        .unwrap_or_else(|_| format!("UID {uid}"));
    let config = std::fs::read_to_string("/etc/login.defs").unwrap_or_default();
    let limit = |key: &str, default| {
        config
            .lines()
            .find_map(|line| {
                let mut fields = line.split_whitespace();
                if fields.next()? != key {
                    return None;
                }
                fields.next()?.parse().ok()
            })
            .unwrap_or(default)
    };
    let passwd = std::fs::read("/etc/passwd").unwrap_or_default();
    let others = local_users(
        &String::from_utf8_lossy(&passwd),
        uid,
        limit("UID_MIN", 1000),
        limit("UID_MAX", 60000),
    );
    UsersModule::new(current, others)
}

fn local_users(passwd: &str, current: u32, min: u32, max: u32) -> Vec<String> {
    passwd
        .lines()
        .filter_map(|line| {
            let [name, _, uid, _, gecos, _, shell] =
                line.split(':').collect::<Vec<_>>().try_into().ok()?;
            let uid = uid.parse::<u32>().ok()?;
            if uid == current
                || !(min..=max).contains(&uid)
                || name.is_empty()
                || matches!(shell.rsplit('/').next(), Some("false" | "nologin"))
            {
                return None;
            }
            Some(display_name(
                name,
                gecos.split(',').next().unwrap_or_default(),
            ))
        })
        .collect()
}

fn display_name(login: &str, name: &str) -> String {
    if name.is_empty() || name == login {
        login.to_owned()
    } else {
        format!("{name} · {login}")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lists_other_local_interactive_users_only() {
        let data = "root:x:0:0::/:/bin/sh\nme:x:1000:1000::/:/bin/sh\nlee:x:1001:1001:Lee,,:/:/bin/sh\nsvc:x:1002:1002::/:/usr/sbin/nologin\ninvalid";
        assert_eq!(super::local_users(data, 1000, 1000, 60000), ["Lee · lee"]);
    }
}
