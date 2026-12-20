//! Real-sink behavioral profiles modeled from hardware captures.
//!
//! [`SinkProfile::redmi_a75`] captures the exact observed quirks of the
//! living-room **REDMI Smart TV A75** (`stagefright/1.1 (Linux;Android 10.0)`):
//!
//! 1. **Initiator direction**: after connecting to the source's RTSP port, it
//!    stays silent until the source opens with M1 `OPTIONS *`.
//! 2. **Interleaved M2 `OPTIONS`**: after receiving M3 `GET_PARAMETER` and
//!    before answering it, it sends its own `OPTIONS *` (`CSeq: 1`,
//!    `Require: org.wfa.wfd1.0`).
//! 3. **Non-empty M3 query**: an empty M3 body yields empty capabilities and
//!    the sink drops the connection after `SETUP` without sending `PLAY`.
//! 4. **Separated M4 / M5**: M4 `SET_PARAMETER` must carry the negotiated
//!    `wfd_video_formats` (intersecting `0x00017380` — 720p30 `0x20` is NOT
//!    supported!) plus the echoed `wfd_client_rtp_ports`, and must NOT merge
//!    `wfd_trigger_method: SETUP` (which goes in M5).
//! 5. **Audio codec list**: `LPCM 00000003 00, AAC 00000001 00`.
//! 6. **Independent CSeq counter**: M2 `OPTIONS` (`cseq=1`) -> M6 `SETUP`
//!    (`cseq=2`) -> M7 `PLAY` (`cseq=3`).

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::UdpSocket;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::wfd::rtsp::{Method, RtspMessage, StartLine, write_parameters};
use crate::wfd::transport::RtspTransport;

use super::verify::{MediaReport, MediaVerifier};
use super::{SinkError, SinkReport};

/// Static capabilities and protocol quirks of a modeled Miracast sink.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkProfile {
    pub name: &'static str,
    pub user_agent: &'static str,
    pub video_formats: &'static str,
    pub audio_codecs: &'static str,
    pub default_rtp_port: u16,
    pub content_protection: &'static str,
    pub coupled_sink: &'static str,
    pub uibc_capability: &'static str,
    /// If true, interleaves its own M2 `OPTIONS *` (`Require: org.wfa.wfd1.0`)
    /// between receiving M3 and sending M3 `200 OK`.
    pub interleave_m2_options: bool,
    /// If true, enforces Stagefright's real rejection rules (drops after SETUP
    /// without sending PLAY when M3 is empty, M4/M5 are merged,
    /// `wfd_client_rtp_ports` is missing, or video format is unsupported).
    pub strict_stagefright_checks: bool,
}

impl SinkProfile {
    /// Replay the RS 10 Ultra capability report with the Stagefright harness.
    pub const fn rs10() -> Self {
        Self {
            name: "RS 10 Ultra",
            video_formats: "40 00 02 08 0001DEFF 157C7FFF 00000FFF 00 0000 0000 00 none none,01 08 0001DEFF 157C7FFF 00000FFF 00 0000 0000 00 none none",
            ..Self::redmi_a75()
        }
    }

    /// Captured hardware model of the living-room **REDMI Smart TV A75**
    /// (`stagefright/1.1 (Linux;Android 10.0)`).
    pub const fn redmi_a75() -> Self {
        Self {
            name: "REDMI Smart TV A75",
            user_agent: "stagefright/1.1 (Linux;Android 10.0)",
            // Real advertised value: supports 1080p30 (0x80) and NOT 720p30 (0x20).
            video_formats: "00 00 02 02 00017380 00000000 00000000 00 0000 0000 11 none none",
            audio_codecs: "LPCM 00000003 00, AAC 00000001 00",
            default_rtp_port: 15_550,
            content_protection: "none",
            coupled_sink: "none",
            uibc_capability: "none",
            interleave_m2_options: true,
            strict_stagefright_checks: true,
        }
    }
}

/// Options controlling a profiled mock sink run.
#[derive(Debug)]
pub struct ProfiledSinkOptions {
    pub rtp_socket: Option<UdpSocket>,
    pub expect_setup_play: bool,
    pub max_rtp_packets: Option<usize>,
    pub media_duration: Option<Duration>,
    pub dump_ts: Option<PathBuf>,
    pub expect_audio: bool,
    pub source_host: String,
}

impl Default for ProfiledSinkOptions {
    fn default() -> Self {
        Self {
            rtp_socket: None,
            expect_setup_play: true,
            max_rtp_packets: None,
            media_duration: None,
            dump_ts: None,
            expect_audio: false,
            source_host: "127.0.0.1".to_owned(),
        }
    }
}

/// Extended report produced by [`run_profiled_sink`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfiledSinkReport {
    pub sink: SinkReport,
    pub interleaved_m2_answered: bool,
    pub m4_video_format: Option<String>,
    pub m4_audio_codec: Option<String>,
    pub m4_echoed_rtp_ports: Option<String>,
    pub setup_sent: bool,
    pub play_sent: bool,
    pub session_id: Option<String>,
    pub stagefright_violations: Vec<String>,
    pub media: Option<MediaReport>,
}

impl ProfiledSinkReport {
    /// Human-readable failures across both RTSP invariants and media integrity.
    pub fn issues(&self, expect_audio: bool) -> Vec<String> {
        let mut issues = self.stagefright_violations.clone();
        if !self.sink.cseq_matched {
            issues.push("one or more RTSP replies mismatched CSeq".to_owned());
        }
        if let Some(media) = &self.media {
            issues.extend(media.issues(expect_audio));
        }
        issues
    }
}

fn sink_headers(profile: &SinkProfile, cseq: u32) -> Vec<(String, String)> {
    vec![
        (
            "date".to_owned(),
            "Fri, 18 Dec 2026 14:31:00 +0000".to_owned(),
        ),
        ("user-agent".to_owned(), profile.user_agent.to_owned()),
        ("cseq".to_owned(), cseq.to_string()),
    ]
}

fn status_with_profile(profile: &SinkProfile, cseq: u32, body: Vec<u8>) -> RtspMessage {
    let mut msg = RtspMessage::status(200, "OK", cseq, body);
    let mut headers = vec![
        (
            "date".to_owned(),
            "Fri, 18 Dec 2026 14:31:00 +0000".to_owned(),
        ),
        ("user-agent".to_owned(), profile.user_agent.to_owned()),
    ];
    headers.append(&mut msg.headers);
    msg.headers = headers;
    msg
}

fn request_with_profile(
    profile: &SinkProfile,
    method: Method,
    uri: &str,
    cseq: u32,
    extra_headers: Vec<(String, String)>,
) -> RtspMessage {
    let mut headers = sink_headers(profile, cseq);
    headers.extend(extra_headers);
    RtspMessage {
        start: StartLine::Request {
            method,
            uri: uri.to_owned(),
            version: "RTSP/1.0".to_owned(),
        },
        headers,
        body: Vec::new(),
    }
}

fn parse_cea_bitmap(video_formats: &str) -> Option<u32> {
    let tokens: Vec<&str> = video_formats.split_whitespace().collect();
    if tokens.len() < 5 {
        return None;
    }
    u32::from_str_radix(tokens[4], 16).ok()
}

fn video_formats_compatible(sink_caps: &str, selected: &str) -> bool {
    match (parse_cea_bitmap(sink_caps), parse_cea_bitmap(selected)) {
        (Some(sink), Some(sel)) => sel != 0 && (sink & sel) == sel,
        _ => false,
    }
}

fn build_m3_response_body(profile: &SinkProfile, requested: &[String], rtp_port: u16) -> Vec<u8> {
    let mut params = BTreeMap::new();
    let wants = |name: &str| requested.iter().any(|item| item == name);

    if wants("wfd_video_formats") {
        params.insert(
            "wfd_video_formats".to_owned(),
            profile.video_formats.to_owned(),
        );
    }
    if wants("wfd_audio_codecs") {
        params.insert(
            "wfd_audio_codecs".to_owned(),
            profile.audio_codecs.to_owned(),
        );
    }
    if wants("wfd_content_protection") {
        params.insert(
            "wfd_content_protection".to_owned(),
            profile.content_protection.to_owned(),
        );
    }
    if wants("wfd_uibc_capability") {
        params.insert(
            "wfd_uibc_capability".to_owned(),
            profile.uibc_capability.to_owned(),
        );
    }
    if wants("wfd_coupled_sink") {
        params.insert(
            "wfd_coupled_sink".to_owned(),
            profile.coupled_sink.to_owned(),
        );
    }
    if wants("wfd_client_rtp_ports") {
        params.insert(
            "wfd_client_rtp_ports".to_owned(),
            format!("RTP/AVP/UDP;unicast {rtp_port} 0 mode=play"),
        );
    }
    write_parameters(&params)
}

fn parse_requested_names(body: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(body)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| line.split(':').next().unwrap_or(line).trim().to_owned())
        .collect()
}

fn read_next<S: Read + Write>(
    transport: &mut RtspTransport<S>,
    report: &mut SinkReport,
) -> Result<RtspMessage, SinkError> {
    let Some(msg) = transport.read_message()? else {
        return Err(SinkError::Unexpected(
            "source closed the RTSP connection mid-negotiation".to_owned(),
        ));
    };
    report.received.push(msg.clone());
    Ok(msg)
}

/// Run a profiled mock sink (such as [`SinkProfile::redmi_a75`]) against a
/// live WFD initiator source.
pub fn run_profiled_sink<S: Read + Write>(
    mut transport: RtspTransport<S>,
    profile: &SinkProfile,
    options: &ProfiledSinkOptions,
) -> Result<ProfiledSinkReport, SinkError> {
    let rtp_port = options
        .rtp_socket
        .as_ref()
        .and_then(|s| s.local_addr().ok())
        .map(|addr| addr.port())
        .unwrap_or(profile.default_rtp_port);

    let mut report = ProfiledSinkReport {
        sink: SinkReport {
            received: Vec::new(),
            source_parameters: Vec::new(),
            cseq_matched: true,
            source_triggered_setup: false,
            rtp_packets_received: 0,
            rtp_bytes_received: 0,
        },
        interleaved_m2_answered: false,
        m4_video_format: None,
        m4_audio_codec: None,
        m4_echoed_rtp_ports: None,
        setup_sent: false,
        play_sent: false,
        session_id: None,
        stagefright_violations: Vec::new(),
        media: None,
    };

    // 1. Source opens with M1 OPTIONS *.
    let m1 = read_next(&mut transport, &mut report.sink)?;
    if !matches!(
        &m1.start,
        StartLine::Request {
            method: Method::Options,
            ..
        }
    ) {
        return Err(SinkError::Unexpected(format!(
            "expected source M1 OPTIONS, got {:?}",
            m1.start
        )));
    }
    let m1_cseq = m1
        .header("cseq")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1);
    let m1_reply = status_with_profile(profile, m1_cseq, Vec::new());
    transport.send(&m1_reply)?;
    let mut expected_source_cseq = m1_cseq + 1;

    // 2. Source sends M3 GET_PARAMETER.
    let m3 = read_next(&mut transport, &mut report.sink)?;
    if !matches!(
        &m3.start,
        StartLine::Request {
            method: Method::GetParameter,
            ..
        }
    ) {
        return Err(SinkError::Unexpected(format!(
            "expected source M3 GET_PARAMETER, got {:?}",
            m3.start
        )));
    }
    let m3_cseq = m3
        .header("cseq")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(2);
    if profile.strict_stagefright_checks && m3_cseq != expected_source_cseq {
        report.stagefright_violations.push(format!(
            "expected M3 CSeq {expected_source_cseq}, got {m3_cseq}"
        ));
    }
    expected_source_cseq = m3_cseq + 1;
    let requested = parse_requested_names(&m3.body);
    if profile.strict_stagefright_checks && requested.is_empty() {
        report
            .stagefright_violations
            .push("M3 GET_PARAMETER body was empty".to_owned());
    }

    // 3. Real Redmi A75 interleaves its own M2 OPTIONS * before answering M3.
    let mut sink_cseq = 1u32;
    if profile.interleave_m2_options {
        let m2 = request_with_profile(
            profile,
            Method::Options,
            "*",
            sink_cseq,
            vec![("require".to_owned(), "org.wfa.wfd1.0".to_owned())],
        );
        transport.send(&m2)?;
        let m2_reply = read_next(&mut transport, &mut report.sink)?;
        match &m2_reply.start {
            StartLine::Status { code: 200, .. } => {
                if m2_reply.header("cseq") != Some(&sink_cseq.to_string()) {
                    report.sink.cseq_matched = false;
                }
                report.interleaved_m2_answered = true;
            }
            other => {
                return Err(SinkError::Unexpected(format!(
                    "expected 200 OK to interleaved M2 OPTIONS, got {other:?}"
                )));
            }
        }
        sink_cseq += 1;
    }

    // 4. Send M3 200 OK with the sink's capabilities.
    let m3_body = build_m3_response_body(profile, &requested, rtp_port);
    transport.send(&status_with_profile(profile, m3_cseq, m3_body))?;

    // 5. Wait for M4 SET_PARAMETER (source parameters).
    let m4 = read_next(&mut transport, &mut report.sink)?;
    if !matches!(
        &m4.start,
        StartLine::Request {
            method: Method::SetParameter,
            ..
        }
    ) {
        return Err(SinkError::Unexpected(format!(
            "expected source M4 SET_PARAMETER, got {:?}",
            m4.start
        )));
    }
    let m4_cseq = m4
        .header("cseq")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(3);
    if profile.strict_stagefright_checks && m4_cseq != expected_source_cseq {
        report.stagefright_violations.push(format!(
            "expected M4 CSeq {expected_source_cseq}, got {m4_cseq}"
        ));
    }
    expected_source_cseq = m4_cseq + 1;
    let m4_params = m4
        .parameters()
        .map_err(|err| SinkError::Unexpected(format!("invalid M4 parameters: {err}")))?;
    report.sink.source_parameters = m4_params
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    report.m4_video_format = m4_params.get("wfd_video_formats").cloned();
    report.m4_audio_codec = m4_params.get("wfd_audio_codecs").cloned();
    report.m4_echoed_rtp_ports = m4_params.get("wfd_client_rtp_ports").cloned();

    let merged_trigger = m4_params
        .get("wfd_trigger_method")
        .is_some_and(|v| v == "SETUP");
    if merged_trigger {
        report.sink.source_triggered_setup = true;
        if profile.strict_stagefright_checks {
            report.stagefright_violations.push(
                "M4 SET_PARAMETER merged wfd_trigger_method: SETUP (must be separate M5)"
                    .to_owned(),
            );
        }
    }
    if profile.strict_stagefright_checks {
        match &report.m4_video_format {
            None => report
                .stagefright_violations
                .push("M4 SET_PARAMETER omitted wfd_video_formats".to_owned()),
            Some(selected) if !video_formats_compatible(profile.video_formats, selected) => {
                report.stagefright_violations.push(format!(
                    "M4 wfd_video_formats '{selected}' is not compatible with {} caps '{}'",
                    profile.name, profile.video_formats
                ));
            }
            Some(_) => {}
        }
        match &report.m4_echoed_rtp_ports {
            None => report
                .stagefright_violations
                .push("M4 SET_PARAMETER omitted echoed wfd_client_rtp_ports".to_owned()),
            Some(ports) if crate::wfd::session::parse_client_rtp_port(ports) != Some(rtp_port) => {
                report.stagefright_violations.push(format!(
                    "M4 wfd_client_rtp_ports '{ports}' did not match sink RTP port {rtp_port}"
                ));
            }
            Some(_) => {}
        }
        if let Some(audio) = &report.m4_audio_codec
            && !audio.starts_with("AAC ")
            && !audio.starts_with("LPCM ")
            && audio != "none"
        {
            report.stagefright_violations.push(format!(
                "M4 wfd_audio_codecs '{audio}' is not supported by {}",
                profile.name
            ));
        }
    }
    transport.send(&status_with_profile(profile, m4_cseq, Vec::new()))?;

    // 6. Wait for separate M5 SET_PARAMETER (wfd_trigger_method: SETUP).
    if !merged_trigger {
        let m5 = read_next(&mut transport, &mut report.sink)?;
        if !matches!(
            &m5.start,
            StartLine::Request {
                method: Method::SetParameter,
                ..
            }
        ) {
            return Err(SinkError::Unexpected(format!(
                "expected source M5 SET_PARAMETER trigger, got {:?}",
                m5.start
            )));
        }
        let m5_cseq = m5
            .header("cseq")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(4);
        if profile.strict_stagefright_checks && m5_cseq != expected_source_cseq {
            report.stagefright_violations.push(format!(
                "expected M5 CSeq {expected_source_cseq}, got {m5_cseq}"
            ));
        }
        let m5_params = m5
            .parameters()
            .map_err(|err| SinkError::Unexpected(format!("invalid M5 parameters: {err}")))?;
        if m5_params
            .get("wfd_trigger_method")
            .is_some_and(|v| v == "SETUP")
        {
            report.sink.source_triggered_setup = true;
        } else {
            report
                .stagefright_violations
                .push("M5 SET_PARAMETER did not carry wfd_trigger_method: SETUP".to_owned());
        }
        transport.send(&status_with_profile(profile, m5_cseq, Vec::new()))?;
    }

    if !options.expect_setup_play {
        return Ok(report);
    }

    // 7. Sink drives M6 SETUP.
    let stream_uri = format!("rtsp://{}/wfd1.0/streamid=0", options.source_host);
    let setup = request_with_profile(
        profile,
        Method::Setup,
        &stream_uri,
        sink_cseq,
        vec![(
            "transport".to_owned(),
            format!(
                "RTP/AVP/UDP;unicast;client_port={rtp_port}-{}",
                rtp_port + 1
            ),
        )],
    );
    transport.send(&setup)?;
    report.setup_sent = true;
    let setup_reply = read_next(&mut transport, &mut report.sink)?;
    if setup_reply.header("cseq") != Some(&sink_cseq.to_string()) {
        report.sink.cseq_matched = false;
    }
    if !matches!(setup_reply.start, StartLine::Status { code: 200, .. }) {
        return Err(SinkError::Unexpected(format!(
            "source rejected SETUP: {:?}",
            setup_reply.start
        )));
    }
    let session_id = setup_reply
        .header("session")
        .map(|s| s.split(';').next().unwrap_or(s).trim().to_owned());
    if profile.strict_stagefright_checks && session_id.as_deref().is_none_or(str::is_empty) {
        report
            .stagefright_violations
            .push("SETUP 200 OK omitted Session header".to_owned());
    }
    let transport_hdr = setup_reply.header("transport");
    if profile.strict_stagefright_checks {
        match transport_hdr {
            None => report
                .stagefright_violations
                .push("SETUP 200 OK omitted Transport header".to_owned()),
            Some(value) if !value.contains("client_port=") || !value.contains("server_port=") => {
                report.stagefright_violations.push(format!(
                    "SETUP Transport '{value}' missing client_port/server_port"
                ));
            }
            Some(_) => {}
        }
    }
    report.session_id = session_id.clone();
    sink_cseq += 1;

    // Faithfully replicate Android 10 stagefright/1.1: if earlier negotiation
    // violated expectations, drop the RTSP connection right after SETUP without
    // ever sending PLAY.
    if profile.strict_stagefright_checks && !report.stagefright_violations.is_empty() {
        return Ok(report);
    }

    // 8. Sink drives M7 PLAY.
    let mut play_headers = Vec::new();
    if let Some(id) = &session_id {
        play_headers.push(("session".to_owned(), id.clone()));
    }
    let play = request_with_profile(profile, Method::Play, &stream_uri, sink_cseq, play_headers);
    transport.send(&play)?;
    report.play_sent = true;
    let play_reply = read_next(&mut transport, &mut report.sink)?;
    if play_reply.header("cseq") != Some(&sink_cseq.to_string()) {
        report.sink.cseq_matched = false;
    }
    if !matches!(play_reply.start, StartLine::Status { code: 200, .. }) {
        return Err(SinkError::Unexpected(format!(
            "source rejected PLAY: {:?}",
            play_reply.start
        )));
    }
    sink_cseq += 1;

    // 9. Receive and verify RTP / MPEG-2 TS media if an RTP socket is bound.
    if let Some(socket) = &options.rtp_socket {
        let mut verifier = MediaVerifier::new();
        if let Some(path) = &options.dump_ts {
            verifier = verifier.with_dump_path(path).map_err(|err| {
                SinkError::Unexpected(format!("cannot create --dump-ts file: {err}"))
            })?;
        }
        let _ = socket.set_read_timeout(Some(Duration::from_millis(150)));
        let deadline = options.media_duration.map(|d| Instant::now() + d);
        let max_packets = options.max_rtp_packets.unwrap_or(usize::MAX);
        let mut buf = [0u8; 2048];
        let mut idle_rounds = 0u32;

        while (verifier.report().rtp_packets as usize) < max_packets {
            if let Some(dl) = deadline
                && Instant::now() >= dl
            {
                break;
            }
            match socket.recv_from(&mut buf) {
                Ok((len, _)) => {
                    idle_rounds = 0;
                    verifier.push_datagram(&buf[..len]);
                }
                Err(err)
                    if err.kind() == std::io::ErrorKind::WouldBlock
                        || err.kind() == std::io::ErrorKind::TimedOut =>
                {
                    idle_rounds += 1;
                    if options.media_duration.is_none()
                        && options.max_rtp_packets.is_none()
                        && idle_rounds >= 10
                    {
                        break;
                    }
                }
                Err(err) => {
                    log::warn!("sink RTP receive error: {err}");
                    break;
                }
            }
        }

        let media = verifier.finish();
        report.sink.rtp_packets_received = media.rtp_packets;
        report.sink.rtp_bytes_received = media.rtp_bytes;
        report.media = Some(media);
    }

    // 10. Clean teardown request (best-effort if the source already closed).
    if let Some(id) = &session_id {
        let teardown = request_with_profile(
            profile,
            Method::Teardown,
            &stream_uri,
            sink_cseq,
            vec![("session".to_owned(), id.clone())],
        );
        let _ = transport.send(&teardown);
    }

    Ok(report)
}
