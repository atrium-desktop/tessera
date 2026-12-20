//! Media streaming driver: MPEG-2 TS muxing, RTP packetization, and UDP transmission
//! with simultaneous RTSP session maintenance.

use std::fs::File;
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::adaptation::{MediaController, Observation};
use super::audio::AudioFrameSource;
use super::pattern::FrameSource;
use super::rtcp::RtcpSender;
use super::timing::{Budget, Timings};
use super::udp::UdpMediaSender;
use crate::wfd::rtp::{DEFAULT_TS_RTP_PAYLOAD, H264_CLOCK_RATE, RtpPacketizer};
use crate::wfd::session::{Effect, WfdSourceSession};
use crate::wfd::transport::{RtspTransport, TransportError};
use crate::wfd::ts::{TsLayout, TsMuxer};

fn contains_idr(annex_b: &[u8]) -> bool {
    annex_b
        .windows(4)
        .any(|w| w[..3] == [0, 0, 1] && w[3] & 0x1f == 5)
}

fn ticks(elapsed: Duration) -> u64 {
    (elapsed.as_nanos() * u128::from(H264_CLOCK_RATE) / 1_000_000_000) as u64
}

/// Configuration for a streaming run.
#[derive(Debug, Clone)]
pub struct StreamConfig {
    /// Only a live, grant-driven encoder participates in adaptation.
    pub controller: Option<MediaController>,
    /// Target frame rate in frames per second (default 30).
    pub fps: u32,
    /// Stop streaming after this many frames, if set.
    pub max_frames: Option<u64>,
    /// Stop streaming after this duration, if set.
    pub max_duration: Option<Duration>,
    /// RTP Synchronization Source identifier.
    pub ssrc: u32,
    /// Checked at frame boundaries and while waiting for transmit space.
    /// A cast service needs this for an operator-initiated stop that is not a
    /// process kill.
    pub stop: Option<Arc<AtomicBool>>,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            controller: None,
            fps: 30,
            max_frames: None,
            max_duration: None,
            ssrc: 0x1234_5678,
            stop: None,
        }
    }
}

/// Why a media stream stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamTermination {
    /// Reached configured maximum duration.
    DurationLimit,
    /// Reached configured maximum frame count.
    FrameLimit,
    /// The pre-muxed TS file ended.
    SourceExhausted,
    /// The sink sent TEARDOWN.
    SinkTeardown,
    /// The peer closed the RTSP control connection.
    PeerClosed,
    /// Operator cancelled / interrupted the stream.
    UserInterrupt,
    /// An I/O or transport error occurred.
    Error(String),
}

impl StreamConfig {
    fn check_live_limits(
        &self,
        elapsed: Duration,
        stalled: Duration,
    ) -> Result<(), StreamTermination> {
        if self
            .stop
            .as_ref()
            .is_some_and(|stop| stop.load(Ordering::Relaxed))
        {
            return Err(StreamTermination::UserInterrupt);
        }
        if self.max_duration.is_some_and(|limit| elapsed >= limit) {
            return Err(StreamTermination::DurationLimit);
        }
        if stalled >= Duration::from_secs(1) {
            return Err(StreamTermination::Error(
                "RTP send queue stalled for one second".into(),
            ));
        }
        Ok(())
    }
}

impl std::fmt::Display for StreamTermination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DurationLimit => write!(f, "reached duration limit"),
            Self::FrameLimit => write!(f, "reached frame limit"),
            Self::SourceExhausted => write!(f, "media file ended"),
            Self::SinkTeardown => write!(f, "sink requested teardown"),
            Self::PeerClosed => write!(f, "peer closed RTSP connection"),
            Self::UserInterrupt => write!(f, "interrupted by operator"),
            Self::Error(reason) => write!(f, "streaming error: {reason}"),
        }
    }
}

/// Statistics collected during a media streaming session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamStats {
    /// Latest confirmed encoder budget, when supported.
    pub final_peak_mbps: Option<u8>,
    pub frames_sent: u64,
    /// Frames whose socket admission and UDP enqueue time exceed one period.
    pub slow_sends: u64,
    /// Cumulative excess admission and enqueue time in whole frame periods.
    pub excess_periods: u64,
    pub audio_frames_sent: u64,
    pub rtp_packets_sent: u64,
    pub bytes_sent: u64,
    pub duration: Duration,
    pub termination: StreamTermination,
    /// A terminal audio capture/encode error, if audio stopped mid-session.
    pub audio_failure: Option<String>,
    /// An RTCP sender-report failure, if one occurred.
    pub rtcp_failure: Option<String>,
}

impl StreamStats {
    /// Calculate average video bitrate in bits per second.
    pub fn average_bitrate_bps(&self) -> u64 {
        let secs = self.duration.as_secs_f64();
        if secs > 0.001 {
            ((self.bytes_sent * 8) as f64 / secs) as u64
        } else {
            0
        }
    }
}

// The live transport has a short read timeout. Limit the work per turn
// so an active control channel cannot starve media or cancellation.
fn service_control<S: Read + Write>(
    transport: &mut RtspTransport<S>,
    session: &mut WfdSourceSession,
) -> Result<(), StreamTermination> {
    for _ in 0..8 {
        match transport.read_message() {
            Ok(Some(inbound)) => {
                let (outbound, effects) = session.on_message(&inbound);
                for msg in outbound {
                    transport
                        .send(&msg)
                        .map_err(|e| StreamTermination::Error(format!("RTSP send failed: {e}")))?;
                }
                if effects.contains(&Effect::Terminate) {
                    return Err(StreamTermination::SinkTeardown);
                }
            }
            Ok(None) => return Err(StreamTermination::PeerClosed),
            Err(TransportError::Timeout) => break,
            Err(e) => {
                return Err(StreamTermination::Error(format!(
                    "RTSP transport error: {e}"
                )));
            }
        }
    }
    Ok(())
}

// Keep exactly one pending datagram. A dropped TS fragment can invalidate
// all dependent pictures until the next IDR. A second FIFO adds latency.
fn send_live(
    mut send: impl FnMut() -> std::io::Result<()>,
    mut on_pressure: impl FnMut() -> Result<(), StreamTermination>,
) -> Result<u32, StreamTermination> {
    let mut retries = 0;
    loop {
        match send() {
            Ok(()) => return Ok(retries),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) =>
            {
                on_pressure()?;
                retries += 1;
            }
            Err(err) => return Err(StreamTermination::Error(format!("UDP send failed: {err}"))),
        }
    }
}

/// Keep control and cancellation responsive both before granting an encode
/// request and while retrying an already packetized datagram.
fn service_pressure<S: Read + Write>(
    config: &StreamConfig,
    start: Instant,
    blocked: Instant,
    transport: &mut RtspTransport<S>,
    session: &mut WfdSourceSession,
) -> Result<(), StreamTermination> {
    config.check_live_limits(start.elapsed(), blocked.elapsed())?;
    let retry_at = Instant::now() + Duration::from_millis(1);
    service_control(transport, session)?;
    if let Some(wait) = retry_at.checked_duration_since(Instant::now()) {
        std::thread::sleep(wait);
    }
    config.check_live_limits(start.elapsed(), blocked.elapsed())
}

fn await_capacity(
    mut writable: impl FnMut() -> std::io::Result<bool>,
    mut on_pressure: impl FnMut() -> Result<(), StreamTermination>,
) -> Result<(), StreamTermination> {
    loop {
        match writable() {
            Ok(true) => return Ok(()),
            Ok(false) => on_pressure()?,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => on_pressure()?,
            Err(e) => return Err(StreamTermination::Error(format!("UDP poll failed: {e}"))),
        }
    }
}

/// Drive media streaming while servicing the RTSP control session.
pub fn stream<S: Read + Write, F: FrameSource>(
    mut transport: RtspTransport<S>,
    session: &mut WfdSourceSession,
    mut media_sender: UdpMediaSender,
    mut frame_source: F,
    mut audio: Option<Box<dyn AudioFrameSource>>,
    rtcp: Option<RtcpSender>,
    mut config: StreamConfig,
) -> (StreamStats, RtspTransport<S>) {
    let mut controller = config.controller.take();
    media_sender.configure_live_video();
    let mut muxer = if audio.is_some() {
        TsMuxer::with_audio(TsLayout::default())
    } else {
        TsMuxer::default()
    };
    let mut rtp_packetizer = RtpPacketizer::new(config.ssrc);

    let fps = config.fps.clamp(1, 120);
    let mut last_pat = None;
    let mut queue_peak = controller.as_ref().map(|rate| rate.applied);
    let nominal_interval = Duration::from_nanos(1_000_000_000 / fps as u64);

    let budget = Budget::new(
        controller
            .as_ref()
            .map_or(nominal_interval, MediaController::longest_interval),
        controller.as_ref().is_some_and(|r| r.low_latency),
        audio.is_some(),
        session.receiver_limits.and_then(|l| l.decoder_latency_ms),
    );
    let presentation_lead = ticks(budget.lead);
    let mut timings = Timings::default();
    let start_time = Instant::now();
    let mut frames_sent = 0u64;
    let mut audio_frames_sent = 0u64;
    let mut audio_failure = None;
    let mut rtcp_failure = None;
    let mut audio_group = Vec::new();
    let mut audio_group_pts = 0u64;
    let mut audio_group_frames = 0usize;
    let mut audio_pts_base: Option<u64> = None;
    let mut next_sr = Instant::now();
    let mut deadline = start_time;
    let mut late_frames = 0u64;
    let mut slow_sends = 0u64;
    let mut admission_total = Duration::ZERO;
    let mut excess = Duration::ZERO;
    let mut previous_picture = start_time;
    let mut ts_dump =
        std::env::var_os("TESSERA_CAST_DUMP_TS").and_then(|path| std::fs::File::create(path).ok());

    // Discard stale audio buffered while waiting for RTSP/portal setup, keeping
    // only a short recent pre-roll (~4 frames ≈ 85 ms) so audio and video start
    // aligned on the same presentation_lead timeline.
    if let Some(source) = audio.as_mut() {
        let mut recent = std::collections::VecDeque::with_capacity(5);
        while let Some(frame) = source.try_next() {
            if recent.len() == 4 {
                recent.pop_front();
            }
            recent.push_back(frame);
        }
        for frame in recent {
            let base = *audio_pts_base.get_or_insert(frame.pts_90k);
            if audio_group_frames == 0 {
                audio_group_pts = presentation_lead + frame.pts_90k.saturating_sub(base);
            }
            audio_group.extend_from_slice(&frame.data);
            audio_group_frames += 1;
            audio_frames_sent += 1;
        }
    }

    let termination;

    'stream_loop: loop {
        let stride = controller.as_ref().map_or(1, |rate| rate.stride);
        let frame_interval = nominal_interval * stride;
        let frame_start = Instant::now();
        let elapsed = frame_start.saturating_duration_since(start_time);

        if let Err(reason) = config.check_live_limits(elapsed, Duration::ZERO) {
            termination = reason;
            break 'stream_loop;
        }

        if let Some(max_frames) = config.max_frames
            && frames_sent >= max_frames
        {
            termination = StreamTermination::FrameLimit;
            break 'stream_loop;
        }

        if let Err(reason) = await_capacity(
            || media_sender.writable(),
            || service_pressure(&config, start_time, frame_start, &mut transport, session),
        ) {
            termination = reason;
            break 'stream_loop;
        }
        let admitted = Instant::now();
        let admission = admitted.duration_since(frame_start);
        admission_total += admission;
        if let Some(sender) = rtcp.as_ref() {
            for report in std::iter::from_fn(|| sender.poll()).take(8) {
                if let Some(rate) = controller.as_mut() {
                    rate.report(report);
                }
                log::debug!(
                    "rtcp rr: ssrc={:#010x} fraction_lost={} cumulative_lost={} highest_seq={} jitter={}",
                    report.source_ssrc,
                    report.fraction_lost,
                    report.cumulative_lost,
                    report.highest_sequence,
                    report.jitter
                );
            }
        }

        if let Some(control) = controller.as_ref() {
            frame_source.grant(control.grant());
        }
        let Some(access_unit) = frame_source.next_access_unit() else {
            termination = StreamTermination::Error("live encoder stopped producing frames".into());
            break 'stream_loop;
        };

        let captured = Instant::now();
        let video_bytes = access_unit.len();
        let idr = log::log_enabled!(log::Level::Debug) && contains_idr(access_unit);
        let source_wait = captured.duration_since(admitted);
        // 1. Mux TS: PAT/PMT every 100 ms (ten per second) and on the first frame.
        let mut ts_data = Vec::with_capacity(access_unit.len() + 512);
        if last_pat.is_none_or(|last| {
            captured.duration_since(last) + frame_interval >= Duration::from_millis(100)
        }) {
            last_pat = Some(captured);
            ts_data.extend_from_slice(&muxer.pat());
            ts_data.extend_from_slice(&muxer.pmt());
        }
        let now = Instant::now();
        let picture_interval = now.duration_since(previous_picture);
        previous_picture = now;
        let clock = ticks(now.duration_since(start_time));
        let pts_90k = clock + presentation_lead;
        let video_pcr = Some(clock);
        deadline += frame_interval;
        if deadline.saturating_duration_since(now) < frame_interval / 2 {
            // Leave a pacing budget after a late capture or admission.
            deadline = now + frame_interval;
        }
        let video_ts = muxer.video_access_unit_with_pcr(access_unit, pts_90k, video_pcr);
        ts_data.extend_from_slice(&video_ts);

        // 1b. Interleave audio in groups of eight AAC frames, as ffmpeg's
        // mpegtsmux does. One tiny PES per 21 ms frame starves some Android
        // audio decoders; a grouped PES keeps the track continuously fed.
        if let Some(source) = audio.as_mut() {
            while let Some(frame) = source.try_next() {
                let base = *audio_pts_base.get_or_insert(frame.pts_90k);
                if audio_group_frames == 0 {
                    audio_group_pts = presentation_lead + frame.pts_90k.saturating_sub(base);
                }
                audio_group.extend_from_slice(&frame.data);
                audio_group_frames += 1;
                audio_frames_sent += 1;
                if audio_group_frames == 8 {
                    if let Some(audio_ts) = muxer.audio_access_unit(&audio_group, audio_group_pts) {
                        ts_data.extend_from_slice(&audio_ts);
                    } else {
                        log::warn!(
                            "cast: dropping oversized audio group ({} bytes)",
                            audio_group.len()
                        );
                    }
                    audio_group.clear();
                    audio_group_frames = 0;
                }
            }
            // Prime the sink on the first frame instead of holding a partial
            // pre-roll group until eight frames have accumulated.
            if frames_sent == 0 && audio_group_frames > 0 {
                if let Some(audio_ts) = muxer.audio_access_unit(&audio_group, audio_group_pts) {
                    ts_data.extend_from_slice(&audio_ts);
                } else {
                    log::warn!(
                        "cast: dropping oversized audio group ({} bytes)",
                        audio_group.len()
                    );
                }
                audio_group.clear();
                audio_group_frames = 0;
            }
            if let Some(reason) = source.failure() {
                audio_failure = Some(reason);
                audio = None;
            }
        }

        if let Some(sender) = rtcp.as_ref()
            && Instant::now() >= next_sr
        {
            let (packets, octets) = media_sender.sender_counts();
            if let Err(error) = sender.send_sr(ticks(start_time.elapsed()) as u32, packets, octets)
            {
                rtcp_failure = Some(format!("RTCP sender report failed: {error}"));
            }
            next_sr = Instant::now() + Duration::from_secs(1);
        }
        // 2. Packetize TS into RTP datagrams (PT 33, 7 TS packets per datagram).
        if let Some(file) = ts_dump.as_mut() {
            let _ = file.write_all(&ts_data);
        }
        // Absolute deadlines prevent the overhead of each sleep from
        // accumulating over a large IDR frame.
        let chunks = ts_data.chunks(DEFAULT_TS_RTP_PAYLOAD);
        let send_start = Instant::now();
        // Reserve time for the timed RTSP read and scheduler wakeup before
        // the next capture tick, even when a large picture has many packets.
        let control_budget = Duration::from_millis(4).min(frame_interval / 4);
        let spacing = deadline
            .saturating_duration_since(send_start)
            .saturating_sub(control_budget)
            / chunks.len().max(1) as u32;
        let mut send_time = Duration::ZERO;
        let mut packetize = Duration::ZERO;
        let mut longest_send = Duration::ZERO;
        let mut longest_call = Duration::ZERO;
        let mut slow_packet = 0;
        let mut retries = 0;
        let packet_count = chunks.len();
        let mut packet_origin = send_start;
        for (index, chunk) in chunks.enumerate() {
            let due = packet_origin + spacing * index as u32;
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            let before_packet = Instant::now();
            let rtp = rtp_packetizer.ts_datagram(chunk, ticks(start_time.elapsed()) as u32);
            let before_send = Instant::now();
            packetize += before_send.duration_since(before_packet);
            match send_live(
                || {
                    let call = Instant::now();
                    let result = media_sender.try_send_rtp(&rtp);
                    longest_call = longest_call.max(call.elapsed());
                    result
                },
                || service_pressure(&config, start_time, before_send, &mut transport, session),
            ) {
                Ok(count) => {
                    retries += count;
                    if count != 0 {
                        // Blocked time is not credit for a burst of stale datagrams.
                        let delayed = before_send.elapsed();
                        packet_origin += delayed;
                        deadline += delayed;
                    }
                }
                Err(reason) => {
                    termination = reason;
                    break 'stream_loop;
                }
            }
            let elapsed = before_send.elapsed();
            send_time += elapsed;
            if elapsed > longest_send {
                longest_send = elapsed;
                slow_packet = index + 1;
            }
        }
        let pressure = admission + send_time;
        slow_sends += u64::from(pressure > frame_interval);
        excess += pressure.saturating_sub(frame_interval);
        frames_sent += 1;
        let control_start = Instant::now();

        if let Some(rate) = controller.as_mut() {
            let Some(capture) = frame_source.capture_feedback() else {
                termination =
                    StreamTermination::Error("missing feedback for live encoder grant".into());
                break;
            };
            timings.record(
                capture,
                frame_interval,
                pressure,
                control_start.duration_since(captured),
                budget,
            );
            rate.observe(Observation {
                now: control_start.duration_since(start_time),
                pressure,
                video_bytes,
                capture,
            });
            if queue_peak.is_some_and(|peak| rate.applied < peak) {
                media_sender.limit_live_queue(u32::from(rate.applied) * 1000);
                queue_peak = Some(rate.applied);
            }
        }

        if let Err(reason) = service_control(&mut transport, session) {
            termination = reason;
            break 'stream_loop;
        }

        // Report sustained jitter without logging every frame or counting
        // intentional packet spacing as socket blocking.
        if frames_sent == 1 {
            log::info!(
                "cast: first picture ready after {picture_interval:?}, source_wait={source_wait:?}"
            );
        } else if picture_interval > frame_interval + frame_interval / 2 {
            late_frames += 1;
            if late_frames <= 5 || late_frames.is_multiple_of(30) {
                log::info!(
                    "cast: late picture {frames_sent}, interval={picture_interval:?}, source_wait={:?}",
                    source_wait
                );
            }
        }
        let control = control_start.elapsed();
        let output = control_start.duration_since(send_start);
        let prepare = send_start.duration_since(captured);
        let slow = pressure.max(packetize).max(control).max(prepare) > frame_interval / 2
            || output > frame_interval + frame_interval / 2;
        if slow || log::log_enabled!(log::Level::Trace) {
            log::log!(
                if slow {
                    log::Level::Debug
                } else {
                    log::Level::Trace
                },
                "cast: output frame={frames_sent} idr={} au={} ts={} packets={packet_count} source={source_wait:?} admission={admission:?} prepare={prepare:?} rtp={packetize:?} enqueue={send_time:?} max_syscall={longest_call:?} max_enqueue={longest_send:?} retries={retries} packet={slow_packet} output={output:?} rtsp={control:?} at_us={}",
                idr,
                video_bytes,
                ts_data.len(),
                start_time.elapsed().as_micros()
            );
        }

        // 4. Pacing: maintain frame rate.
        if let Some(wait) = deadline.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
    }

    log::info!(
        "cast: {late_frames} picture intervals over 1.5 frame periods in {frames_sent} frames, total socket admission={admission_total:?}"
    );

    if controller.is_some() {
        timings.report(budget);
    }

    // Flush the last partial audio group so a short stream still carries it.
    if matches!(
        termination,
        StreamTermination::FrameLimit | StreamTermination::DurationLimit
    ) && audio_group_frames > 0
        && let Some(ts_data) = muxer.audio_access_unit(&audio_group, audio_group_pts)
    {
        for rtp in rtp_packetizer.packetize_ts(&ts_data, ticks(start_time.elapsed()) as u32) {
            if media_sender.try_send_rtp(&rtp).is_err() {
                break;
            }
        }
    }

    let stats = StreamStats {
        final_peak_mbps: controller.as_ref().map(|r| r.applied),
        slow_sends,
        excess_periods: (excess.as_nanos() / nominal_interval.as_nanos()) as u64,
        frames_sent,
        audio_frames_sent,
        rtp_packets_sent: media_sender.packets_sent(),
        bytes_sent: media_sender.bytes_sent(),
        duration: start_time.elapsed(),
        termination,
        audio_failure,
        rtcp_failure,
    };

    (stats, transport)
}

/// Send a pre-muxed MPEG-TS file over the WFD RTP session.
///
/// This is a diagnostic path: it keeps the RTSP/P2P/SETUP/PLAY and RTP/RTCP
/// layers identical to [`stream`] but replaces the hand-written TS muxer with a
/// known-good file. If a sink accepts this file's audio and not the muxer's, the
/// defect is in the muxer, not in the handshake or transport.
pub fn stream_ts_file<S: Read + Write>(
    mut transport: RtspTransport<S>,
    session: &mut WfdSourceSession,
    mut media_sender: UdpMediaSender,
    mut file: File,
    rtcp: Option<RtcpSender>,
    config: StreamConfig,
    duration: Duration,
) -> (StreamStats, RtspTransport<S>) {
    let file_len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let mut rtp_packetizer = RtpPacketizer::new(config.ssrc);
    let start_time = Instant::now();
    let mut sent_bytes = 0u64;
    let mut next_sr = Instant::now();
    let mut rtcp_failure = None;
    let bytes_per_second = file_len as f64 / duration.as_secs_f64().max(0.1);
    let termination;

    'file_loop: loop {
        if config
            .stop
            .as_ref()
            .is_some_and(|stop| stop.load(Ordering::Relaxed))
        {
            termination = StreamTermination::UserInterrupt;
            break;
        }
        if config
            .max_duration
            .is_some_and(|limit| start_time.elapsed() >= limit)
        {
            termination = StreamTermination::DurationLimit;
            break;
        }

        let target = Duration::from_secs_f64(sent_bytes as f64 / bytes_per_second);
        let elapsed = start_time.elapsed();
        if target > elapsed {
            std::thread::sleep(target - elapsed);
        }

        let mut chunk = vec![0u8; DEFAULT_TS_RTP_PAYLOAD];
        let read = match file.read(&mut chunk) {
            Ok(0) => {
                termination = StreamTermination::SourceExhausted;
                break;
            }
            Ok(read) => read,
            Err(error) => {
                termination = StreamTermination::Error(format!("TS file read failed: {error}"));
                break;
            }
        };
        chunk.truncate(read);
        sent_bytes += read as u64;
        let timestamp = ticks(start_time.elapsed()) as u32;
        for rtp in rtp_packetizer.packetize_ts(&chunk, timestamp) {
            if let Err(error) = media_sender.send_rtp_packet(&rtp) {
                termination = StreamTermination::Error(format!("UDP send failed: {error}"));
                break 'file_loop;
            }
        }

        if let Some(sender) = rtcp.as_ref()
            && Instant::now() >= next_sr
        {
            let (packets, octets) = media_sender.sender_counts();
            if let Err(error) = sender.send_sr(timestamp, packets, octets) {
                rtcp_failure = Some(format!("RTCP sender report failed: {error}"));
            }
            next_sr = Instant::now() + Duration::from_secs(1);
        }

        loop {
            match transport.read_message() {
                Ok(Some(inbound)) => {
                    let (outbound, effects) = session.on_message(&inbound);
                    for message in outbound {
                        if let Err(error) = transport.send(&message) {
                            termination =
                                StreamTermination::Error(format!("RTSP send failed: {error}"));
                            break 'file_loop;
                        }
                    }
                    if effects.contains(&Effect::Terminate) {
                        termination = StreamTermination::SinkTeardown;
                        break 'file_loop;
                    }
                }
                Ok(None) => {
                    termination = StreamTermination::PeerClosed;
                    break 'file_loop;
                }
                Err(TransportError::Timeout) => break,
                Err(error) => {
                    termination = StreamTermination::Error(format!("RTSP read failed: {error}"));
                    break 'file_loop;
                }
            }
        }
    }

    let stats = StreamStats {
        final_peak_mbps: None,
        slow_sends: 0,
        excess_periods: 0,
        frames_sent: 0,
        audio_frames_sent: 0,
        rtp_packets_sent: media_sender.packets_sent(),
        bytes_sent: media_sender.bytes_sent(),
        duration: start_time.elapsed(),
        termination,
        audio_failure: None,
        rtcp_failure,
    };
    (stats, transport)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::audio::AudioFrame;
    use crate::media::pattern::TestPatternSource;
    use crate::wfd::parameters::SourceParameters;
    use crate::wfd::rtp::{MP2T_PAYLOAD_TYPE, RtpPacket, TS_PACKET_LEN};
    use std::net::UdpSocket;
    use std::sync::mpsc;

    #[test]
    fn pressure_defers_capture_until_one_admission_and_respects_teardown() {
        let mut samples = [false, false, true].into_iter();
        let mut waits = 0;
        await_capacity(
            || Ok(samples.next().unwrap()),
            || {
                waits += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(waits, 2);
        assert_eq!(
            await_capacity(|| Ok(false), || Err(StreamTermination::SinkTeardown)),
            Err(StreamTermination::SinkTeardown)
        );
    }

    #[test]
    fn operator_and_duration_limits_take_precedence_over_queue_timeout() {
        let second = Duration::from_secs(1);
        let mut cfg = StreamConfig::default();
        assert!(matches!(
            cfg.check_live_limits(second, second),
            Err(StreamTermination::Error(_))
        ));
        cfg.max_duration = Some(second);
        assert_eq!(
            cfg.check_live_limits(second, second),
            Err(StreamTermination::DurationLimit)
        );
        cfg.stop = Some(Arc::new(AtomicBool::new(true)));
        assert_eq!(
            cfg.check_live_limits(second, second),
            Err(StreamTermination::UserInterrupt)
        );
    }

    #[test]
    fn teardown_during_pressure_stops_before_resending() {
        let (input, read_rx) = mpsc::channel();
        let (write_tx, reply) = mpsc::channel();
        for byte in b"TEARDOWN rtsp://localhost/wfd1.0 RTSP/1.0\r\nCSeq: 2\r\nSession: 1\r\n\r\n" {
            input.send(*byte).unwrap();
        }
        let mut transport = RtspTransport::new(TestDuplex { read_rx, write_tx });
        let mut session = WfdSourceSession::new(SourceParameters::new("00 00 02 10"));
        let mut attempts = 0;
        let result = send_live(
            || {
                attempts += 1;
                assert_eq!(attempts, 1);
                Err(std::io::ErrorKind::WouldBlock.into())
            },
            || service_control(&mut transport, &mut session),
        );
        assert_eq!(result, Err(StreamTermination::SinkTeardown));
        assert!(
            reply
                .try_iter()
                .collect::<Vec<_>>()
                .starts_with(b"RTSP/1.0 200")
        );
    }

    #[test]
    fn backpressure_retries_the_same_packet_and_honors_cancellation() {
        let mut attempts = 0;
        let mut polls = 0;
        let res = send_live(
            || {
                attempts += 1;
                if attempts < 3 {
                    Err(std::io::ErrorKind::WouldBlock.into())
                } else {
                    Ok(())
                }
            },
            || {
                polls += 1;
                Ok(())
            },
        );
        assert_eq!(res, Ok(2));
        assert_eq!(polls, 2);
        let res = send_live(
            || Err(std::io::ErrorKind::WouldBlock.into()),
            || Err(StreamTermination::UserInterrupt),
        );
        assert_eq!(res, Err(StreamTermination::UserInterrupt));
        assert!(matches!(
            send_live(
                || Err(std::io::ErrorKind::PermissionDenied.into()),
                || panic!()
            ),
            Err(StreamTermination::Error(_))
        ));
    }

    #[test]
    fn identifies_idr_after_parameter_sets_and_both_start_codes() {
        assert!(contains_idr(&[0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x65]));
        assert!(contains_idr(&[0, 0, 0, 1, 0x25]));
        assert!(!contains_idr(&[0, 0, 1, 0x41, 0x65, 0, 0, 1]));
    }
    struct TestDuplex {
        read_rx: mpsc::Receiver<u8>,
        write_tx: mpsc::Sender<u8>,
    }

    impl Read for TestDuplex {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.read_rx.try_recv() {
                Ok(byte) => {
                    buf[0] = byte;
                    let mut count = 1;
                    while count < buf.len() {
                        match self.read_rx.try_recv() {
                            Ok(b) => {
                                buf[count] = b;
                                count += 1;
                            }
                            Err(_) => break,
                        }
                    }
                    Ok(count)
                }
                Err(mpsc::TryRecvError::Empty) => Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "would block",
                )),
                Err(mpsc::TryRecvError::Disconnected) => Ok(0),
            }
        }
    }

    impl Write for TestDuplex {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            for b in buf {
                self.write_tx.send(*b).map_err(|e| {
                    std::io::Error::new(std::io::ErrorKind::BrokenPipe, e.to_string())
                })?;
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_loopback_receiver_report_reaches_the_next_encoder_grant() {
        use crate::media::adaptation::{CaptureFeedback, Grant};
        struct PullSource(u8);
        impl FrameSource for PullSource {
            fn grant(&mut self, grant: Grant) {
                self.0 = grant.peak;
            }
            fn capture_feedback(&self) -> Option<CaptureFeedback> {
                Some(CaptureFeedback {
                    applied: self.0,
                    ..Default::default()
                })
            }
            fn next_access_unit(&mut self) -> Option<&[u8]> {
                Some(&[0, 0, 1, 0x65, 0x80])
            }
            fn resolution(&self) -> (u32, u32) {
                (1280, 720)
            }
            fn fps(&self) -> u32 {
                30
            }
        }

        let sink = UdpSocket::bind("127.0.0.1:0").unwrap();
        let target = sink.local_addr().unwrap();
        let sender = UdpMediaSender::bind_ephemeral(target).unwrap();
        let config = StreamConfig {
            controller: Some(MediaController::new(
                Default::default(),
                None,
                None,
                30,
                None,
            )),
            max_duration: Some(Duration::from_millis(2500)),
            ..Default::default()
        };
        let rtcp = RtcpSender::bind("127.0.0.1:0".parse().unwrap(), target, config.ssrc).unwrap();
        let mut rr = [0u8; 32];
        rr[..4].copy_from_slice(&[0x81, 201, 0, 7]);
        rr[8..12].copy_from_slice(&config.ssrc.to_be_bytes());
        rr[12] = 12;
        rr[16..20].copy_from_slice(&42u32.to_be_bytes());
        sink.send_to(&rr, rtcp.local_addr().unwrap()).unwrap();
        let (_sink_tx, read_rx) = mpsc::channel();
        let (write_tx, _sink_rx) = mpsc::channel();
        let mut session = WfdSourceSession::new(SourceParameters::new(
            crate::session::VALIDATED_VIDEO_FORMATS,
        ));
        let (stats, _) = stream(
            RtspTransport::new(TestDuplex { read_rx, write_tx }),
            &mut session,
            sender,
            PullSource(4),
            None,
            Some(rtcp),
            config,
        );
        assert_eq!(stats.termination, StreamTermination::DurationLimit);
        assert_eq!(stats.final_peak_mbps, Some(3));
    }

    #[test]
    fn streamer_transmits_frames_and_terminates_on_limit() {
        let receiver = UdpSocket::bind("127.0.0.1:0").expect("bind receiver");
        let receiver_addr = receiver.local_addr().expect("receiver addr");

        let sender = UdpMediaSender::bind_ephemeral(receiver_addr).expect("bind sender");

        let (_sink_tx, caster_rx) = mpsc::channel();
        let (caster_tx, _sink_rx) = mpsc::channel();

        let duplex = TestDuplex {
            read_rx: caster_rx,
            write_tx: caster_tx,
        };
        let transport = RtspTransport::new(duplex);

        let params = SourceParameters::new("00 00 02 10");
        let mut session = WfdSourceSession::new(params);

        let config = StreamConfig {
            controller: None,
            fps: 60,
            max_frames: Some(3),
            max_duration: None,
            ssrc: 0x9999,
            stop: None,
        };

        let (stats, _) = stream(
            transport,
            &mut session,
            sender,
            TestPatternSource::new(60),
            None,
            None,
            config,
        );

        assert_eq!(stats.frames_sent, 3);
        assert_eq!(stats.termination, StreamTermination::FrameLimit);
        assert!(stats.rtp_packets_sent > 0);
        assert!(stats.bytes_sent > 0);

        // Receive one datagram from receiver socket to verify RTP and TS sync byte
        let mut buf = [0u8; 1500];
        let (len, _) = receiver.recv_from(&mut buf).expect("recv udp packet");
        assert!(len > 12);
        let parsed = RtpPacket::parse(&buf[..len]).expect("parse rtp");
        assert_eq!(parsed.payload_type, MP2T_PAYLOAD_TYPE);
        assert_eq!(parsed.ssrc, 0x9999);
        // First byte of MPEG-2 TS packet must be sync byte 0x47
        assert_eq!(parsed.payload[0], 0x47);
        assert_eq!(parsed.payload.len() % TS_PACKET_LEN, 0);
        assert!(!parsed.marker);

        // The first datagram starts with PAT, PMT, then a video PES.
        let video = &parsed.payload[2 * TS_PACKET_LEN..3 * TS_PACKET_LEN];
        assert_ne!(video[5] & 0x10, 0, "missing PCR");
        let pcr = video[6..11]
            .iter()
            .fold(0u64, |n, &b| (n << 8) | u64::from(b))
            >> 7;
        let pes = &video[5 + usize::from(video[4])..];
        assert_eq!(&pes[..4], &[0, 0, 1, 0xe0]);
        let pts = (u64::from((pes[9] >> 1) & 7) << 30)
            | (u64::from(u16::from_be_bytes([pes[10], pes[11]]) >> 1) << 15)
            | u64::from(u16::from_be_bytes([pes[12], pes[13]]) >> 1);
        assert_eq!(pts - pcr, 22_500, "keep a 250 ms decode buffer");
        assert_eq!(&pes[14..19], &[0, 0, 0, 1, 9], "expected an AVC delimiter");
    }

    struct TestAudio {
        frame: Option<AudioFrame>,
    }

    impl AudioFrameSource for TestAudio {
        fn try_next(&mut self) -> Option<AudioFrame> {
            self.frame.take()
        }
    }

    #[test]
    fn streamer_interleaves_audio_into_the_same_ts_and_rtp_flow() {
        let receiver = UdpSocket::bind("127.0.0.1:0").expect("bind receiver");
        let receiver_addr = receiver.local_addr().expect("receiver addr");
        let sender = UdpMediaSender::bind_ephemeral(receiver_addr).expect("bind sender");

        let (_sink_tx, caster_rx) = mpsc::channel();
        let (caster_tx, _sink_rx) = mpsc::channel();
        let transport = RtspTransport::new(TestDuplex {
            read_rx: caster_rx,
            write_tx: caster_tx,
        });

        let params = SourceParameters::new("00 00 02 10");
        let mut session = WfdSourceSession::new(params);
        let audio = TestAudio {
            frame: Some(AudioFrame {
                data: vec![0xaa; 200],
                pts_90k: 0,
            }),
        };
        let config = StreamConfig {
            controller: None,
            fps: 60,
            max_frames: Some(3),
            max_duration: None,
            ssrc: 0x9999,
            stop: None,
        };

        let (stats, _) = stream(
            transport,
            &mut session,
            sender,
            TestPatternSource::new(60),
            Some(Box::new(audio)),
            None,
            config,
        );
        assert_eq!(stats.audio_frames_sent, 1);
        assert_eq!(stats.frames_sent, 3);

        receiver
            .set_read_timeout(Some(Duration::from_millis(100)))
            .expect("receiver timeout");
        let audio_pid = TsLayout::default().audio_pid;
        let mut buf = [0u8; 1500];
        let mut saw_audio = false;
        while let Ok((len, _)) = receiver.recv_from(&mut buf) {
            let packet = RtpPacket::parse(&buf[..len]).expect("parse rtp");
            assert_eq!(packet.payload_type, MP2T_PAYLOAD_TYPE);
            for ts in packet.payload.chunks_exact(TS_PACKET_LEN) {
                let pid = (u16::from(ts[1] & 0x1f) << 8) | u16::from(ts[2]);
                if pid == audio_pid {
                    saw_audio = true;
                }
            }
            if saw_audio {
                break;
            }
        }
        assert!(
            saw_audio,
            "the audio PID must travel in the video TS/RTP flow"
        );
    }
}
