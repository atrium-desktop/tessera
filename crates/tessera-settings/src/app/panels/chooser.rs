//! Portal calls run on a dedicated connection, away from the Wayland loop.
use std::collections::HashMap;
use tessera_dbus::{Connection, FromValue, MessageStream, Value};

/// Cancellation is distinct from a missing portal or an unreadable photo.
pub(super) fn choose(title: &str) -> Result<Option<String>, ()> {
    let bus = Connection::session().map_err(|_| ())?;
    const RESPONSES: &str = concat!(
        "type='signal',sender='org.freedesktop.portal.Desktop',",
        "interface='org.freedesktop.portal.Request',member='Response'"
    );
    let signals = MessageStream::for_match_rule(&bus, RESPONSES).map_err(|_| ())?;
    let options = HashMap::<String, Value>::new();
    let reply = bus
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.FileChooser"),
            "OpenFile",
            &("", title, options),
        )
        .map_err(|_| ())?;
    let [Value::ObjectPath(handle)] = reply.body.as_slice() else {
        return Err(());
    };
    let sender = reply.sender.ok_or(())?;
    loop {
        let event = signals.next().ok_or(())?;
        if event.sender.as_ref() != Some(&sender) || event.path.as_ref() != Some(handle) {
            continue;
        }
        let mut body = event.body.into_iter();
        match body.next() {
            Some(Value::Uint32(1)) => return Ok(None),
            Some(Value::Uint32(0)) => {}
            _ => return Err(()),
        }
        let mut data =
            HashMap::<String, Value>::from_value(body.next().ok_or(())?).map_err(|_| ())?;
        let uris = Vec::<String>::from_value(data.remove("uris").ok_or(())?).map_err(|_| ())?;
        return local_file(uris.first().ok_or(())?).map(Some).ok_or(());
    }
}

fn local_file(uri: &str) -> Option<String> {
    let path = uri.strip_prefix("file://")?;
    if !path.starts_with('/') {
        return None;
    }
    let mut bytes = path.bytes();
    let mut out = Vec::new();
    while let Some(b) = bytes.next() {
        out.push(if b == b'%' {
            let high = (bytes.next()? as char).to_digit(16)?;
            let low = (bytes.next()? as char).to_digit(16)?;
            (high * 16 + low) as u8
        } else {
            b
        });
    }
    String::from_utf8(out).ok()
}
#[cfg(test)]
#[test]
fn accepts_only_local_file_uris() {
    assert_eq!(
        local_file("file:///tmp/a%20b%2B.png").as_deref(),
        Some("/tmp/a b+.png")
    );
    for uri in [
        "file://remote/a",
        "https://example.test/image",
        "file:///a%2",
    ] {
        assert_eq!(local_file(uri), None);
    }
}
