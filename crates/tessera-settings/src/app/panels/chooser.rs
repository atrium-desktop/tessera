//! Portal calls run on a dedicated connection, away from the Wayland loop.
use std::collections::HashMap;
use tessera_dbus::{Connection, FromValue, MessageStream, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FileFilter {
    Any,
    Image,
    Video,
    Model3d,
    ImageOrVideo,
}

fn filter_entry(label: &str, patterns: &[&str]) -> Value {
    let rules = patterns
        .iter()
        .map(|pat| Value::Struct(vec![Value::Uint32(0), Value::String((*pat).into())]))
        .collect();
    Value::Struct(vec![
        Value::String(label.into()),
        Value::Array("(us)".into(), rules),
    ])
}

fn portal_filters(filter: FileFilter) -> Option<Value> {
    const IMAGES: &[&str] = &[
        "*.png", "*.jpg", "*.jpeg", "*.webp", "*.gif", "*.bmp", "*.tif", "*.tiff", "*.qoi",
    ];
    const VIDEOS: &[&str] = &["*.mp4", "*.webm", "*.mkv", "*.mov", "*.m4v", "*.avi"];
    const MODELS: &[&str] = &["*.glb"];

    let mut entries = match filter {
        FileFilter::Any => return None,
        FileFilter::Image => vec![filter_entry("Images", IMAGES)],
        FileFilter::Video => vec![filter_entry("Videos", VIDEOS)],
        FileFilter::Model3d => vec![filter_entry("3D Models (.glb)", MODELS)],
        FileFilter::ImageOrVideo => vec![
            filter_entry("Images", IMAGES),
            filter_entry("Videos", VIDEOS),
        ],
    };
    entries.push(filter_entry("All files", &["*"]));
    Some(Value::Variant(Box::new(Value::Array(
        "(sa(us))".into(),
        entries,
    ))))
}

/// Cancellation is distinct from a missing portal or an unreadable file.
pub(super) fn choose(title: &str) -> Result<Option<String>, ()> {
    choose_filtered(title, FileFilter::Any)
}

/// Open the XDG FileChooser portal with optional file-type filters.
pub(super) fn choose_filtered(title: &str, filter: FileFilter) -> Result<Option<String>, ()> {
    let bus = Connection::session().map_err(|_| ())?;
    const RESPONSES: &str = concat!(
        "type='signal',sender='org.freedesktop.portal.Desktop',",
        "interface='org.freedesktop.portal.Request',member='Response'"
    );
    let signals = MessageStream::for_match_rule(&bus, RESPONSES).map_err(|_| ())?;
    let mut options = HashMap::<String, Value>::new();
    if let Some(filters) = portal_filters(filter) {
        options.insert("filters".into(), filters);
    }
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
