//! The per-user Unix-socket protocol between the compositor and
//! `tessera-bluetoothd` (ADR-0339).
//!
//! One framed JSON request/response stream: a 4-byte big-endian length followed
//! by a JSON body, with a 1 MiB ceiling. The socket lives in
//! `$XDG_RUNTIME_DIR` (mode 0600) so the filesystem is the credential.

use std::io::{self, Read, Write};
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::backend::{BackendKind, BluetoothNotice, BluetoothSnapshot};

/// Bumped whenever [`Request`] or [`Event`] changes shape.
pub const PROTOCOL_VERSION: u32 = 1;

/// A command from the compositor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Request {
    Hello { version: u32 },
    Subscribe,
    SetEnabled { enabled: bool },
    Scan,
    Pair { address: String },
    Connect { address: String },
    Disconnect { address: String },
    Forget { address: String },
    Shutdown,
}

/// A push from the service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Event {
    HelloAck {
        version: u32,
        backend: BackendKind,
        available: bool,
    },
    Status {
        status: BluetoothSnapshot,
    },
    Notice {
        notice: BluetoothNotice,
    },
    Error {
        message: String,
    },
}

/// `$XDG_RUNTIME_DIR/tessera-bluetoothd.sock`.
///
/// Without a runtime directory, the socket lives in a per-user directory under
/// the temporary directory rather than directly in `/tmp`: a predictable
/// shared path would let another user pre-bind the socket. Both client and
/// service refuse a parent they do not own or one that is group/world-writable.
pub fn default_socket_path() -> PathBuf {
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        return PathBuf::from(runtime).join("tessera-bluetoothd.sock");
    }
    // SAFETY: `getuid` has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    std::env::temp_dir()
        .join(format!("tessera-bluetooth-{uid}"))
        .join("tessera-bluetoothd.sock")
}

/// Write one length-prefixed JSON frame.
pub fn write_frame<W: Write, T: Serialize>(writer: &mut W, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let length = u32::try_from(bytes.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "frame too large"))?;
    writer.write_all(&length.to_be_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

/// Read one length-prefixed JSON frame. `Ok(None)` is a clean EOF.
pub fn read_frame<R: Read, T: DeserializeOwned>(reader: &mut R) -> io::Result<Option<T>> {
    let mut length = [0u8; 4];
    match reader.read_exact(&mut length) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let length = u32::from_be_bytes(length) as usize;
    if length > (1 << 20) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame exceeds the 1 MiB limit",
        ));
    }
    let mut bytes = vec![0u8; length];
    reader.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_desktop::system::{BluetoothDevice, BluetoothKind, BluetoothLinkState};

    #[test]
    fn requests_and_events_round_trip_across_every_shape() {
        let requests = [
            Request::Hello {
                version: PROTOCOL_VERSION,
            },
            Request::Subscribe,
            Request::SetEnabled { enabled: true },
            Request::Scan,
            Request::Pair {
                address: "AA:BB:CC:DD:EE:01".to_owned(),
            },
            Request::Connect {
                address: "AA:BB:CC:DD:EE:01".to_owned(),
            },
            Request::Disconnect {
                address: "AA:BB:CC:DD:EE:01".to_owned(),
            },
            Request::Forget {
                address: "AA:BB:CC:DD:EE:01".to_owned(),
            },
            Request::Shutdown,
        ];
        for request in requests {
            let mut buffer = Vec::new();
            write_frame(&mut buffer, &request).expect("write");
            let decoded: Option<Request> =
                read_frame(&mut std::io::Cursor::new(buffer)).expect("read");
            assert_eq!(decoded, Some(request));
        }

        let events = [
            Event::HelloAck {
                version: PROTOCOL_VERSION,
                backend: BackendKind::Bluez,
                available: true,
            },
            Event::Status {
                status: BluetoothSnapshot {
                    available: true,
                    backend: BackendKind::Bluez,
                    enabled: Some(true),
                    state: BluetoothLinkState::Connected,
                    devices: vec![BluetoothDevice {
                        address: "AA:BB:CC:DD:EE:01".to_owned(),
                        name: "Headphones".to_owned(),
                        kind: BluetoothKind::Audio,
                        connected: true,
                        paired: true,
                        trusted: true,
                    }],
                    last_error: None,
                },
            },
            Event::Notice {
                notice: BluetoothNotice::Power { enabled: true },
            },
            Event::Notice {
                notice: BluetoothNotice::Failed,
            },
            Event::Error {
                message: "bluez unavailable".to_owned(),
            },
        ];
        for event in events {
            let mut buffer = Vec::new();
            write_frame(&mut buffer, &event).expect("write");
            let decoded: Option<Event> =
                read_frame(&mut std::io::Cursor::new(buffer)).expect("read");
            assert_eq!(decoded, Some(event));
        }
    }

    #[test]
    fn a_clean_eof_is_none_and_an_oversized_frame_is_refused() {
        let mut cursor = std::io::Cursor::new(Vec::new());
        let decoded: Option<Request> = read_frame(&mut cursor).expect("clean EOF");
        assert_eq!(decoded, None);

        let mut cursor = std::io::Cursor::new(vec![0x00, 0x20, 0x00, 0x00]);
        let error = read_frame::<_, Request>(&mut cursor).expect_err("must refuse");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn the_default_socket_lives_in_the_runtime_directory() {
        assert_eq!(
            default_socket_path()
                .file_name()
                .and_then(|name| name.to_str()),
            Some("tessera-bluetoothd.sock")
        );
    }
}
