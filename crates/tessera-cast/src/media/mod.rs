//! Media streaming pipeline (MPEG-2 TS over RTP, UDP delivery, and frame sources).
//!
//! A WFD source delivers H.264 video packaged in MPEG-2 Transport Stream (ISO/IEC 13818-1)
//! inside RTP datagrams (RFC 2250, payload type 33) transmitted over UDP to the sink's
//! negotiated RTP port.

pub mod adaptation;
pub mod audio;
pub mod desktop;
pub mod h264;
pub(crate) mod motion;
pub mod pattern;
pub mod portal;
pub mod record;
pub mod rtcp;
pub mod stream;
mod timing;
pub mod udp;

pub use audio::{AacCapture, AudioFrame, AudioFrameSource, AudioSourceKind};
pub use desktop::{DesktopCaptureError, DesktopCaptureSource};
pub use h264::H264AccessUnitReader;
pub use pattern::{FrameSource, TEST_PATTERN_720P, TestPatternSource};
pub use portal::{PipeWireStreamInfo, PortalError, ScreenCastSession};
pub use record::{RecordError, RecordOptions, RecordReport, record_screen};
pub use rtcp::RtcpSender;
pub use stream::{StreamConfig, StreamStats, StreamTermination, stream, stream_ts_file};
pub use udp::UdpMediaSender;
