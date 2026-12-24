//! Wire vocabulary shared by the controller and the two paced producers.
//! Existing socket-pair and Vista clients use the same one-byte requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Action {
    Frame = b'F',
    Play = b'f',
    Pause = b'i',
    Serial = b'?',
    Patch = b'P',
    Opaque = b'o',
    Alpha = b't',
    Hide = b'h',
    Remove = b'x',
    Quit = b'q',
}

impl TryFrom<u8> for Action {
    type Error = std::io::Error;
    fn try_from(byte: u8) -> Result<Self, Self::Error> {
        use Action::*;
        [
            Frame, Play, Pause, Serial, Patch, Opaque, Alpha, Hide, Remove, Quit,
        ]
        .into_iter()
        .find(|cmd| *cmd as u8 == byte)
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "unknown scene command")
        })
    }
}
