//! A scripted Wi-Fi Display **sink**: the other side of the handshake.
//!
//! Two uses, one implementation:
//!
//! - **Tests.** `cargo nextest run` drives the real caster loop against this over a
//!   socketpair, so the whole exchange is exercised on every run with no
//!   radio, no GPU, and no television. That is what keeps the iteration loop
//!   cheap: a fix costs a compile, not a hardware session.
//! - **A manual harness.** `tessera-cast sink --connect 127.0.0.1:7236` makes a
//!   local fake sink that **connects to a running source** and drives the exchange, so
//!   the source's full trace can be inspected without a sink device present.
//!
//! A scripted sink proves the *caster's* behaviour. It cannot prove that a real
//! sink accepts our parameter values — that still needs hardware
//! ([ADR-0192](../docs/adr/0192-first-party-miracast-caster.md) §8), which is why
//! it reports what it received instead of asserting the values are correct.

pub mod profile;
pub mod verify;

pub use profile::{ProfiledSinkOptions, ProfiledSinkReport, SinkProfile, run_profiled_sink};
pub use verify::{MediaReport, MediaVerifier};

use std::io::{Read, Write};

use crate::wfd::rtsp::{Method, RtspMessage, StartLine};
use crate::wfd::transport::{RtspTransport, TransportError};

/// What the sink offers the caster during negotiation.
#[derive(Debug)]
pub struct SinkScript {
    /// The `wfd_video_formats` value this sink advertises.
    pub video_formats: String,
    /// Whether to go on to `SETUP` and `PLAY` after the trigger exchange.
    pub expect_setup_play: bool,
    /// Target number of RTP datagrams to receive after PLAY before concluding.
    pub receive_rtp_packets: Option<usize>,
    /// Optional UDP socket to receive RTP media on.
    pub rtp_socket: Option<std::net::UdpSocket>,
}

impl Default for SinkScript {
    fn default() -> Self {
        Self {
            video_formats: "00 00 02 10 00000000 00000000 00 0000 0000 00 none none".to_owned(),
            expect_setup_play: false,
            receive_rtp_packets: None,
            rtp_socket: None,
        }
    }
}

/// What the sink observed, for a caller to assert on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkReport {
    /// Every message the sink received, in order.
    pub received: Vec<RtspMessage>,
    /// The `wfd_*` parameters the source advertised in its `GET_PARAMETER` reply.
    pub source_parameters: Vec<(String, String)>,
    /// Whether every response the sink received echoed its `CSeq`.
    pub cseq_matched: bool,
    /// Whether the source sent the `SETUP` trigger a source must send after the
    /// sink asks for one.
    pub source_triggered_setup: bool,
    /// Total RTP packets received by the sink, if an RTP socket was monitored.
    pub rtp_packets_received: u64,
    /// Total RTP bytes received.
    pub rtp_bytes_received: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SinkError {
    Transport(TransportError),
    /// The source answered with a message the sink could not use.
    Unexpected(String),
}

impl std::fmt::Display for SinkError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(error) => write!(formatter, "{error}"),
            Self::Unexpected(reason) => write!(formatter, "sink: {reason}"),
        }
    }
}

impl std::error::Error for SinkError {}

impl From<TransportError> for SinkError {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

/// Run the sink side of a WFD negotiation to completion.
///
/// The sink drives the nominal order (it is the side that asks for a session), and
/// it answers any request the source interleaves — a source is allowed to send its
/// trigger while the sink is waiting for a reply.
pub fn run<S: Read + Write>(
    mut transport: RtspTransport<S>,
    script: &SinkScript,
) -> Result<SinkReport, SinkError> {
    let mut report = SinkReport {
        received: Vec::new(),
        source_parameters: Vec::new(),
        cseq_matched: true,
        source_triggered_setup: false,
        rtp_packets_received: 0,
        rtp_bytes_received: 0,
    };

    // 1. The source opens with OPTIONS. Answer it.
    let opening = next(&mut transport, &mut report)?;
    if !matches!(
        &opening.start,
        StartLine::Request {
            method: Method::Options,
            ..
        }
    ) {
        return Err(SinkError::Unexpected(format!(
            "expected the source to open with OPTIONS, got {:?}",
            opening.start
        )));
    }
    reply(&mut transport, opening.header("cseq"), Vec::new())?;

    // 2. Ask for the source's capabilities.
    transport.send(&RtspMessage::request(
        Method::GetParameter,
        "rtsp://localhost/wfd1.0",
        1,
        Vec::new(),
    ))?;
    let capabilities = expect_response(&mut transport, &mut report, "1")?;
    report.source_parameters = capabilities
        .parameters()
        .map(|parameters| parameters.into_iter().collect())
        .unwrap_or_default();

    // 3. Ask the source to start a session.
    let mut body = std::collections::BTreeMap::new();
    body.insert("wfd_trigger_method".to_owned(), "SETUP".to_owned());
    transport.send(&RtspMessage::request(
        Method::SetParameter,
        "rtsp://localhost/wfd1.0",
        2,
        crate::wfd::rtsp::write_parameters(&body),
    ))?;
    let _ = expect_response(&mut transport, &mut report, "2")?;

    // 4. The source must now send its own SETUP trigger; answer it.
    let trigger = next(&mut transport, &mut report)?;
    if let Ok(parameters) = trigger.parameters()
        && parameters
            .get("wfd_trigger_method")
            .is_some_and(|value| value == "SETUP")
    {
        report.source_triggered_setup = true;
    }
    reply(&mut transport, trigger.header("cseq"), Vec::new())?;

    // 5. Optionally go on to SETUP and PLAY. The caster does not implement the
    //    streaming loop, so by default it stops after the trigger exchange and
    //    asking further would block; the flag makes that explicit rather than
    //    hiding it in a timeout.
    if script.expect_setup_play {
        for (cseq, method) in [(3u32, Method::Setup), (4u32, Method::Play)] {
            transport.send(&RtspMessage::request(
                method,
                "rtsp://localhost/wfd1.0/streamid=0",
                cseq,
                Vec::new(),
            ))?;
            let expected = cseq.to_string();
            let _ = expect_response(&mut transport, &mut report, &expected)?;
        }

        if let Some(socket) = &script.rtp_socket {
            let mut buf = [0u8; 1500];
            let _ = socket.set_read_timeout(Some(std::time::Duration::from_millis(500)));
            let max = script.receive_rtp_packets.unwrap_or(usize::MAX);
            while (report.rtp_packets_received as usize) < max {
                match socket.recv_from(&mut buf) {
                    Ok((len, _)) => {
                        report.rtp_packets_received += 1;
                        report.rtp_bytes_received += len as u64;
                    }
                    Err(_) => {
                        // Check if caster closed or sent TEARDOWN
                        match transport.read_message() {
                            Ok(Some(msg)) => {
                                if matches!(
                                    msg.start,
                                    StartLine::Request {
                                        method: Method::Teardown,
                                        ..
                                    }
                                ) {
                                    let _ = reply(&mut transport, msg.header("cseq"), Vec::new());
                                    break;
                                }
                            }
                            Ok(None) => break,
                            Err(TransportError::Timeout) => {}
                            Err(_) => break,
                        }
                    }
                }
            }
        }
    }

    Ok(report)
}

/// Drive the sink side as Miracast actually specifies it: **the sink is the
/// RTSP client**. The caller has already connected to the source's control port;
/// this function sends `OPTIONS` first, asks for the source's parameters,
/// requests a session, and (when the script says so) runs `SETUP`/`PLAY`.
///
/// This is the counterpart of [`crate::cast::handshake_as_server`], and the pair
/// is what proves the real direction without a radio or a television.
pub fn run_client<S: Read + Write>(
    mut transport: RtspTransport<S>,
    script: &SinkScript,
) -> Result<SinkReport, SinkError> {
    let mut report = SinkReport {
        received: Vec::new(),
        source_parameters: Vec::new(),
        cseq_matched: true,
        source_triggered_setup: false,
        rtp_packets_received: 0,
        rtp_bytes_received: 0,
    };

    // M1: the sink opens the session.
    transport.send(&RtspMessage::request(Method::Options, "*", 1, Vec::new()))?;
    let _ = expect_response(&mut transport, &mut report, "1")?;

    // M3: ask for the source's WFD parameters.
    transport.send(&RtspMessage::request(
        Method::GetParameter,
        "rtsp://localhost/wfd1.0",
        2,
        Vec::new(),
    ))?;
    let capabilities = expect_response(&mut transport, &mut report, "2")?;
    report.source_parameters = capabilities
        .parameters()
        .map(|parameters| parameters.into_iter().collect())
        .unwrap_or_default();

    let rtp_port = script
        .rtp_socket
        .as_ref()
        .and_then(|socket| socket.local_addr().ok())
        .map(|address| address.port())
        .unwrap_or(19_000);

    // M4/M5: tell the source where to send media and ask it to start.
    let mut body = std::collections::BTreeMap::new();
    body.insert(
        "wfd_client_rtp_ports".to_owned(),
        format!("RTP/AVP/UDP;unicast {rtp_port} 0 mode=play"),
    );
    body.insert("wfd_trigger_method".to_owned(), "SETUP".to_owned());
    transport.send(&RtspMessage::request(
        Method::SetParameter,
        "rtsp://localhost/wfd1.0",
        3,
        crate::wfd::rtsp::write_parameters(&body),
    ))?;
    let _ = expect_response(&mut transport, &mut report, "3")?;

    // The source answers with its own SETUP trigger; answer it.
    let trigger = next(&mut transport, &mut report)?;
    if let Ok(parameters) = trigger.parameters()
        && parameters
            .get("wfd_trigger_method")
            .is_some_and(|value| value == "SETUP")
    {
        report.source_triggered_setup = true;
    }
    reply(&mut transport, trigger.header("cseq"), Vec::new())?;

    if script.expect_setup_play {
        let mut setup = RtspMessage::request(Method::Setup, "*", 4, Vec::new());
        setup.headers.push((
            "transport".to_owned(),
            format!(
                "RTP/AVP/UDP;unicast;client_port={rtp_port}-{}",
                rtp_port + 1
            ),
        ));
        transport.send(&setup)?;
        let _ = expect_response(&mut transport, &mut report, "4")?;

        transport.send(&RtspMessage::request(Method::Play, "*", 5, Vec::new()))?;
        let _ = expect_response(&mut transport, &mut report, "5")?;

        if let Some(socket) = &script.rtp_socket {
            let mut buffer = [0u8; 1500];
            let _ = socket.set_read_timeout(Some(std::time::Duration::from_millis(500)));
            let max = script.receive_rtp_packets.unwrap_or(usize::MAX);
            while (report.rtp_packets_received as usize) < max {
                match socket.recv_from(&mut buffer) {
                    Ok((len, _)) => {
                        report.rtp_packets_received += 1;
                        report.rtp_bytes_received += len as u64;
                    }
                    Err(_) => break,
                }
            }
        }
    }

    Ok(report)
}

/// Read one message, recording it.
fn next<S: Read + Write>(
    transport: &mut RtspTransport<S>,
    report: &mut SinkReport,
) -> Result<RtspMessage, SinkError> {
    let Some(message) = transport.read_message()? else {
        return Err(SinkError::Unexpected(
            "the source closed the connection mid-negotiation".to_owned(),
        ));
    };
    report.received.push(message.clone());
    Ok(message)
}

/// Read messages until one is a response carrying `expected_cseq`, answering any
/// request the source interleaves.
fn expect_response<S: Read + Write>(
    transport: &mut RtspTransport<S>,
    report: &mut SinkReport,
    expected_cseq: &str,
) -> Result<RtspMessage, SinkError> {
    for _ in 0..8 {
        let message = next(transport, report)?;
        match &message.start {
            StartLine::Status { code, .. } => {
                if message.header("cseq") != Some(expected_cseq) {
                    report.cseq_matched = false;
                }
                if *code != 200 {
                    return Err(SinkError::Unexpected(format!(
                        "the source answered {code} to cseq {expected_cseq}"
                    )));
                }
                return Ok(message);
            }
            StartLine::Request { .. } => {
                // The source interleaved a request; answer it and keep waiting.
                reply(transport, message.header("cseq"), Vec::new())?;
            }
        }
    }
    Err(SinkError::Unexpected(
        "the source never answered the sink's request".to_owned(),
    ))
}

fn reply<S: Read + Write>(
    transport: &mut RtspTransport<S>,
    cseq: Option<&str>,
    body: Vec<u8>,
) -> Result<(), SinkError> {
    let cseq = cseq
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    transport.send(&RtspMessage::status(200, "OK", cseq, body))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cast::{Drain, HandshakeOutcome, accept, handshake, handshake_as_server};
    use crate::wfd::parameters::SourceParameters;
    use crate::wfd::session::WfdSourceSession;
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    /// A socketpair with read/write timeouts, so a protocol deadlock fails a test
    /// instead of stalling the suite.
    fn pair() -> (UnixStream, UnixStream) {
        let (left, right) = UnixStream::pair().expect("socketpair");
        let timeout = Some(Duration::from_secs(5));
        for stream in [&left, &right] {
            stream.set_read_timeout(timeout).expect("read timeout");
            stream.set_write_timeout(timeout).expect("write timeout");
        }
        (left, right)
    }

    /// Drive the real caster and the scripted sink against each other over a
    /// socketpair: no radio, no GPU, no sink device.
    #[test]
    fn the_caster_completes_a_handshake_against_the_scripted_sink() {
        let (caster_side, sink_side) = pair();
        let script = SinkScript::default();

        let sink = std::thread::spawn(move || run(RtspTransport::new(sink_side), &script));

        let mut session = WfdSourceSession::new(
            SourceParameters::new("00 00 02 10")
                .with_presentation_url("rtsp://192.168.49.1/wfd1.0/streamid=0"),
        );
        let (outcome, transport) = handshake(
            RtspTransport::new(caster_side),
            &mut session,
            Instant::now() + Duration::from_secs(10),
            32,
            // Keep serving: the sink still replies to the source's trigger.
            Drain::UntilQuiet(8),
        )
        .expect("handshake");
        // Release the socket: the sink's remaining reads must see EOF, not wait.
        drop(transport);

        assert!(
            outcome.is_streaming(),
            "the caster must reach streaming against a well-behaved sink: {outcome:?}"
        );
        assert_eq!(
            outcome,
            HandshakeOutcome::Streaming {
                presentation_url: "rtsp://192.168.49.1/wfd1.0/streamid=0".to_owned(),
                // The sink's reply to our trigger, answered before it closed.
                drained: 1,
            }
        );

        let report = sink.join().expect("sink thread").expect("sink run");
        assert!(report.cseq_matched, "every reply must echo the sink's CSeq");
        assert!(
            report.source_triggered_setup,
            "a source must send its own SETUP trigger after the sink asks for one"
        );
        let advertised: std::collections::BTreeMap<_, _> =
            report.source_parameters.iter().cloned().collect();
        assert_eq!(advertised["wfd_video_formats"], "00 00 02 10");
        assert_eq!(advertised["wfd_content_protection"], "none");
        assert!(
            !advertised.contains_key("wfd_client_rtp_ports"),
            "the sink's receive port is not a source parameter"
        );
        assert!(
            advertised["wfd_presentation_URL"].contains("rtsp://192.168.49.1/wfd1.0/streamid=0"),
            "{:?}",
            advertised["wfd_presentation_URL"]
        );
    }

    #[test]
    fn a_caster_that_advertises_a_forged_parameter_cannot_hide_it_from_the_sink() {
        // The injection defence, observed from the receiving end: a video-format
        // value carrying a line break must never reach the sink as two parameters.
        let (caster_side, sink_side) = UnixStream::pair().expect("socketpair");
        let script = SinkScript::default();
        let sink = std::thread::spawn(move || run(RtspTransport::new(sink_side), &script));

        let mut session = WfdSourceSession::new(SourceParameters::new(
            "00 00 02 10\r\nwfd_content_protection: HDCP2.2",
        ));
        let _ = handshake(
            RtspTransport::new(caster_side),
            &mut session,
            Instant::now() + Duration::from_secs(10),
            32,
            Drain::None,
        );

        // The sink either sees no negotiation at all (the source failed closed) or
        // sees a clean one; what it must never see is a forged protection value.
        if let Ok(report) = sink.join().expect("sink thread") {
            let forged = report
                .source_parameters
                .iter()
                .any(|(name, value)| name == "wfd_content_protection" && value != "none");
            assert!(!forged, "a forged parameter reached the sink: {report:?}");
        }
    }

    #[test]
    fn the_sink_refuses_a_source_that_opens_with_something_else() {
        let (caster_side, sink_side) = pair();
        let sink =
            std::thread::spawn(move || run(RtspTransport::new(sink_side), &SinkScript::default()));
        // Not a source: it answers instead of opening.
        let mut transport = RtspTransport::new(caster_side);
        transport
            .send(&RtspMessage::status(200, "OK", 0, Vec::new()))
            .expect("send");
        match sink.join().expect("sink thread") {
            Err(SinkError::Unexpected(reason)) => {
                assert!(
                    reason.contains("expected the source to open with OPTIONS"),
                    "{reason}"
                );
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn the_caster_streams_frames_to_scripted_sink_over_udp() {
        use crate::media::{StreamConfig, TestPatternSource, UdpMediaSender, stream};
        use std::net::UdpSocket;

        let (caster_side, sink_side) = pair();
        sink_side
            .set_read_timeout(Some(Duration::from_millis(10)))
            .expect("sink read timeout");
        caster_side
            .set_read_timeout(Some(Duration::from_millis(10)))
            .expect("caster read timeout");

        // Bind ephemeral UDP socket for the sink's RTP receiver
        let sink_udp = UdpSocket::bind("127.0.0.1:0").expect("bind sink udp");
        let sink_udp_addr = sink_udp.local_addr().expect("sink udp addr");
        let sink_udp_clone = sink_udp.try_clone().expect("clone udp");

        let script = SinkScript {
            video_formats: "00 00 02 10".to_owned(),
            expect_setup_play: true,
            receive_rtp_packets: None,
            rtp_socket: Some(sink_udp_clone),
        };

        let sink_thread = std::thread::spawn(move || run(RtspTransport::new(sink_side), &script));

        let mut session = WfdSourceSession::new(
            SourceParameters::new("00 00 02 10")
                .with_presentation_url("rtsp://127.0.0.1/wfd1.0/streamid=0"),
        );

        let (outcome, transport) = handshake(
            RtspTransport::new(caster_side),
            &mut session,
            Instant::now() + Duration::from_secs(10),
            32,
            Drain::UntilQuiet(8),
        )
        .expect("handshake");

        assert!(outcome.is_streaming());

        let media_sender = UdpMediaSender::bind_ephemeral(sink_udp_addr).expect("bind sender");
        let config = StreamConfig {
            controller: None,
            fps: 60,
            max_frames: Some(5),
            max_duration: None,
            ssrc: 0x1122_3344,
            stop: None,
        };

        let (stats, transport) = stream(
            transport,
            &mut session,
            media_sender,
            TestPatternSource::new(60),
            None,
            None,
            config,
        );
        drop(transport);

        assert_eq!(stats.frames_sent, 5);
        assert!(stats.rtp_packets_sent >= 5);

        let report = sink_thread
            .join()
            .expect("sink thread")
            .expect("sink report");
        assert!(report.rtp_packets_received >= 5);
        assert!(report.rtp_bytes_received > 0);
    }

    #[test]
    fn the_source_serves_a_sink_that_connects_and_speaks_first() {
        // The Miracast direction, proven with no radio and no television: the
        // source listens, the sink connects, and the sink's OPTIONS is the first
        // RTSP message on the wire.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind source listener");
        let address = listener.local_addr().expect("listener address");

        let sink = std::thread::spawn(move || {
            let stream = TcpStream::connect(address).expect("sink connects");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("sink read timeout");
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .expect("sink write timeout");
            let script = SinkScript {
                expect_setup_play: true,
                ..SinkScript::default()
            };
            run_client(RtspTransport::new(stream), &script)
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        let stream = accept(&listener, deadline).expect("source accepts the sink");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("source read timeout");
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .expect("source write timeout");

        let mut session = WfdSourceSession::new(
            SourceParameters::new("00 00 02 10")
                .with_presentation_url("rtsp://127.0.0.1/wfd1.0/streamid=0"),
        );
        let (outcome, _) = handshake_as_server(
            RtspTransport::new(stream),
            &mut session,
            deadline,
            64,
            Drain::UntilQuiet(8),
        )
        .expect("handshake as server");
        assert!(
            outcome.is_streaming(),
            "the source must reach streaming when the sink drives the session: {outcome:?}"
        );

        let report = sink.join().expect("sink thread").expect("sink report");
        assert!(
            report.cseq_matched,
            "every answer must echo the sink's CSeq"
        );
        assert!(
            report.source_triggered_setup,
            "a source must return its own SETUP trigger after the sink asks for one"
        );
        let advertised: std::collections::BTreeMap<_, _> =
            report.source_parameters.iter().cloned().collect();
        assert_eq!(advertised["wfd_video_formats"], "00 00 02 10");
    }

    #[test]
    fn redmi_a75_full_initiator_handshake_and_media_stream() {
        use crate::cast::handshake_as_initiator;
        use crate::media::{
            AudioFrame, AudioFrameSource, StreamConfig, TestPatternSource, UdpMediaSender, stream,
        };
        use std::net::UdpSocket;

        struct FakeAacSource(u32);
        impl AudioFrameSource for FakeAacSource {
            fn try_next(&mut self) -> Option<AudioFrame> {
                if self.0 >= 10 {
                    return None;
                }
                let pts_90k = u64::from(self.0) * 1920; // 1024 samples @ 48 kHz
                self.0 += 1;
                // Minimal valid 12-byte ADTS frame header + payload (sync 0xFFF, len=12).
                let data = vec![
                    0xff, 0xf1, 0x4c, 0x80, 0x01, 0x9f, 0xfc, 0xde, 0x04, 0x00, 0x00, 0x1c,
                ];
                Some(AudioFrame { data, pts_90k })
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind source listener");
        let address = listener.local_addr().expect("listener address");
        let sink_udp = UdpSocket::bind("127.0.0.1:0").expect("bind sink udp");
        let sink_udp_addr = sink_udp.local_addr().expect("sink udp addr");

        let sink_thread = std::thread::spawn(move || {
            let tcp = TcpStream::connect(address).expect("sink connects");
            tcp.set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            tcp.set_write_timeout(Some(Duration::from_secs(5)))
                .expect("write timeout");
            let opts = ProfiledSinkOptions {
                rtp_socket: Some(sink_udp),
                expect_setup_play: true,
                max_rtp_packets: Some(15),
                media_duration: Some(Duration::from_secs(2)),
                dump_ts: None,
                expect_audio: true,
                source_host: "127.0.0.1".to_owned(),
            };
            run_profiled_sink(RtspTransport::new(tcp), &SinkProfile::redmi_a75(), &opts)
        });

        let deadline = Instant::now() + Duration::from_secs(5);
        let tcp = accept(&listener, deadline).expect("accept sink");
        tcp.set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        tcp.set_write_timeout(Some(Duration::from_secs(5)))
            .expect("write timeout");

        // Deliberately start with legacy 720p30 (0x20) — source must negotiate
        // down/across to a mode supported by Redmi A75 (e.g. 1080p30 0x80).
        let mut session = WfdSourceSession::new(
            SourceParameters::new(
                "00 00 02 02 00000020 00000000 00000000 00 0000 0000 00 none none",
            )
            .with_presentation_url("rtsp://127.0.0.1/wfd1.0/streamid=0"),
        );
        session.enable_audio();

        let (outcome, mut transport) = handshake_as_initiator(
            RtspTransport::new(tcp),
            &mut session,
            deadline,
            64,
            Drain::None,
        )
        .expect("initiator handshake");
        assert!(outcome.is_streaming(), "{outcome:?}");
        assert_eq!(session.sink_rtp_port(), Some(sink_udp_addr.port()));

        // Wait for the sink's M7 PLAY before starting media.
        let play = transport
            .read_message()
            .expect("read play")
            .expect("play message");
        let (replies, _) = session.on_message(&play);
        for reply in &replies {
            transport.send(reply).expect("send play reply");
        }

        let _ = transport
            .stream()
            .set_read_timeout(Some(Duration::from_millis(5)));
        let sender = UdpMediaSender::bind_ephemeral(sink_udp_addr).expect("bind sender");
        let config = StreamConfig {
            controller: None,
            fps: 30,
            max_frames: Some(15),
            max_duration: None,
            ssrc: 0x00a7_5001,
            stop: None,
        };
        let (stats, _) = stream(
            transport,
            &mut session,
            sender,
            TestPatternSource::new(30),
            Some(Box::new(FakeAacSource(0))),
            None,
            config,
        );
        assert!(stats.frames_sent >= 1);

        let report = sink_thread
            .join()
            .expect("sink thread")
            .expect("redmi a75 report");
        assert!(
            report.interleaved_m2_answered,
            "M2 OPTIONS must be answered"
        );
        assert!(
            report.setup_sent && report.play_sent,
            "must reach M7 PLAY: {report:?}"
        );
        assert_eq!(
            report.m4_video_format.as_deref(),
            Some("00 00 02 02 00000080 00000000 00000000 00 0000 0000 00 none none"),
            "must negotiate 1080p30 supported by Redmi A75"
        );
        assert_eq!(
            report.m4_audio_codec.as_deref(),
            Some("AAC 00000001 00"),
            "must select AAC from comma-separated list"
        );
        let issues = report.issues(true);
        assert!(
            issues.is_empty(),
            "expected clean Redmi A75 session, got: {issues:?}"
        );
        let media = report.media.expect("media report");
        assert!(media.h264_sps > 0 && media.h264_pps > 0 && media.h264_idr > 0);
        assert!(media.aac_adts_frames > 0);
    }

    #[test]
    fn redmi_a75_rejects_incompatible_720p30_and_merged_m4_m5() {
        let (source_side, sink_side) = pair();
        let profile = SinkProfile::redmi_a75();
        let sink_thread = std::thread::spawn(move || {
            let opts = ProfiledSinkOptions {
                expect_setup_play: true,
                ..ProfiledSinkOptions::default()
            };
            run_profiled_sink(RtspTransport::new(sink_side), &profile, &opts)
        });

        let mut src = RtspTransport::new(source_side);
        // M1 OPTIONS
        src.send(&RtspMessage::request(Method::Options, "*", 1, Vec::new()))
            .unwrap();
        let _ = src.read_message().unwrap();

        // M3 GET_PARAMETER (non-empty)
        src.send(&RtspMessage::request(
            Method::GetParameter,
            "rtsp://localhost/wfd1.0",
            2,
            b"wfd_video_formats\r\nwfd_client_rtp_ports\r\n".to_vec(),
        ))
        .unwrap();
        // Answer interleaved M2 OPTIONS
        let m2 = src.read_message().unwrap().unwrap();
        src.send(&RtspMessage::status(
            200,
            "OK",
            m2.header("cseq").unwrap().parse().unwrap(),
            Vec::new(),
        ))
        .unwrap();
        let _m3_ok = src.read_message().unwrap();

        // Buggy merged M4+M5 with unsupported 720p30 (0x20) and no echoed rtp ports.
        src.send(&RtspMessage::request(
            Method::SetParameter,
            "rtsp://localhost/wfd1.0",
            3,
            b"wfd_video_formats: 00 00 02 02 00000020 00000000 00000000 00 0000 0000 00 none none\r\nwfd_trigger_method: SETUP\r\n".to_vec(),
        ))
        .unwrap();
        let _m4_ok = src.read_message().unwrap();

        // Answer M6 SETUP; real A75 must NOT send M7 PLAY afterwards.
        let setup = src.read_message().unwrap().unwrap();
        let mut ok = RtspMessage::status(
            200,
            "OK",
            setup.header("cseq").unwrap().parse().unwrap(),
            Vec::new(),
        );
        ok.headers.push(("session".to_owned(), "1".to_owned()));
        ok.headers.push((
            "transport".to_owned(),
            "RTP/AVP/UDP;unicast;client_port=15550-15551;server_port=19002-19003".to_owned(),
        ));
        src.send(&ok).unwrap();

        let report = sink_thread.join().unwrap().unwrap();
        assert!(report.setup_sent);
        assert!(
            !report.play_sent,
            "strict A75 must drop after SETUP without PLAY"
        );
        assert!(
            report
                .stagefright_violations
                .iter()
                .any(|v| v.contains("merged")),
            "{:?}",
            report.stagefright_violations
        );
        assert!(
            report
                .stagefright_violations
                .iter()
                .any(|v| v.contains("not compatible")),
            "{:?}",
            report.stagefright_violations
        );
        assert!(
            report
                .stagefright_violations
                .iter()
                .any(|v| v.contains("wfd_client_rtp_ports")),
            "{:?}",
            report.stagefright_violations
        );
    }

    #[test]
    fn media_verifier_catches_rtp_loss_and_ts_discontinuity() {
        use crate::wfd::rtp::RtpPacketizer;
        use crate::wfd::ts::{TsLayout, TsMuxer};

        let mut muxer = TsMuxer::new(TsLayout::default());
        let mut pkt = RtpPacketizer::new(0x1234_5678);
        let mut ts = muxer.pat();
        ts.extend_from_slice(&muxer.pmt());
        ts.extend_from_slice(&muxer.video_access_unit(crate::media::TEST_PATTERN_720P, 90_000));
        let mut rtp_packets = pkt.packetize_ts(&ts, 90_000);
        // Also generate a second frame so we can drop the middle packet safely.
        let ts2 = muxer.video_access_unit(crate::media::TEST_PATTERN_720P, 93_000);
        rtp_packets.extend(pkt.packetize_ts(&ts2, 93_000));
        assert!(rtp_packets.len() >= 3);

        let mut verifier = MediaVerifier::new();
        verifier.push_datagram(&rtp_packets[0]);
        // Drop packet 1 to inject both RTP sequence gap and TS continuity error.
        for p in &rtp_packets[2..] {
            verifier.push_datagram(p);
        }
        let report = verifier.finish();
        assert_eq!(report.rtp_sequence_gaps, 1);
        assert_eq!(report.rtp_packets_lost, 1);
        assert!(report.ts_cc_errors >= 1, "expected CC error: {report:?}");
        assert!(!report.issues(false).is_empty());
    }
}
