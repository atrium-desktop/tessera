//! Media-plane verifier for the mock WFD sink: parses RTP (PT=33) and MPEG-2 TS
//! packets, checks sequence/continuity/PCR invariants, inspects H.264 SPS/PPS/IDR
//! and AAC ADTS payloads, and optionally dumps the raw `.ts` stream for offline
//! inspection with `ffprobe`/`ffmpeg`.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::Path;

use crate::wfd::rtp::{MP2T_PAYLOAD_TYPE, RtpDepacketizer, RtpPacket, TS_PACKET_LEN};

/// Aggregated statistics and invariant checks over received RTP/MPEG-2 TS media.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaReport {
    pub rtp_packets: u64,
    pub rtp_bytes: u64,
    pub rtp_parse_errors: u64,
    pub rtp_wrong_payload_type: u64,
    pub rtp_sequence_gaps: u64,
    pub rtp_packets_lost: u64,
    pub rtp_timestamp_regressions: u64,
    pub ts_packets: u64,
    pub ts_sync_errors: u64,
    pub ts_cc_errors: u64,
    pub pat_packets: u64,
    pub pmt_pid: Option<u16>,
    pub pmt_packets: u64,
    pub video_pid: Option<u16>,
    pub audio_pid: Option<u16>,
    pub video_ts_packets: u64,
    pub audio_ts_packets: u64,
    pub pcr_count: u64,
    pub pcr_regressions: u64,
    pub h264_sps: u64,
    pub h264_pps: u64,
    pub h264_idr: u64,
    pub h264_non_idr: u64,
    pub first_idr_had_sps_pps: bool,
    pub aac_adts_frames: u64,
    pub dump_write_errors: u64,
}

impl MediaReport {
    /// Returns a list of human-readable integrity failures (empty when healthy).
    pub fn issues(&self, expect_audio: bool) -> Vec<String> {
        let mut issues = Vec::new();
        if self.rtp_packets == 0 {
            issues.push("no RTP packets received".to_owned());
            return issues;
        }
        if self.rtp_parse_errors > 0 {
            issues.push(format!("{} RTP parse error(s)", self.rtp_parse_errors));
        }
        if self.rtp_wrong_payload_type > 0 {
            issues.push(format!(
                "{} RTP packet(s) with payload type != {MP2T_PAYLOAD_TYPE}",
                self.rtp_wrong_payload_type
            ));
        }
        if self.ts_sync_errors > 0 {
            issues.push(format!(
                "{} MPEG-TS sync byte error(s)",
                self.ts_sync_errors
            ));
        }
        if self.ts_cc_errors > 0 {
            issues.push(format!(
                "{} MPEG-TS continuity counter error(s)",
                self.ts_cc_errors
            ));
        }
        if self.pat_packets == 0 {
            issues.push("missing PAT table (PID 0x0000)".to_owned());
        }
        if self.pmt_packets == 0 {
            issues.push("missing PMT table".to_owned());
        }
        if self.video_pid.is_none() {
            issues.push("PMT did not declare an H.264 video PID (stream_type 0x1b)".to_owned());
        }
        if self.h264_sps == 0 || self.h264_pps == 0 {
            issues.push(format!(
                "missing H.264 parameter sets (SPS={}, PPS={})",
                self.h264_sps, self.h264_pps
            ));
        }
        if self.h264_idr == 0 {
            issues.push("missing H.264 IDR keyframe".to_owned());
        } else if !self.first_idr_had_sps_pps {
            issues.push("first H.264 IDR keyframe was not preceded by SPS and PPS".to_owned());
        }
        if self.pcr_count == 0 {
            issues.push("missing MPEG-TS PCR timestamps".to_owned());
        }
        if self.pcr_regressions > 0 {
            issues.push(format!("{} PCR regression(s)", self.pcr_regressions));
        }
        if self.dump_write_errors > 0 {
            issues.push(format!("{} dump-ts write error(s)", self.dump_write_errors));
        }
        if self.rtp_timestamp_regressions > 0 {
            issues.push(format!(
                "{} RTP timestamp regression(s)",
                self.rtp_timestamp_regressions
            ));
        }
        if expect_audio {
            if self.audio_pid.is_none() {
                issues.push("PMT did not declare an AAC audio PID (stream_type 0x0f)".to_owned());
            } else if self.aac_adts_frames == 0 {
                issues.push("no AAC ADTS frames observed on audio PID".to_owned());
            }
        }
        issues
    }
}

/// Stateful verifier fed with raw UDP datagrams from the WFD source.
pub struct MediaVerifier {
    report: MediaReport,
    depacketizer: RtpDepacketizer,
    last_seq: Option<u16>,
    last_ts: Option<u32>,
    last_pcr: Option<u64>,
    last_cc: BTreeMap<u16, u8>,
    video_pes_buf: Vec<u8>,
    audio_pes_buf: Vec<u8>,
    dump_file: Option<File>,
}

impl Default for MediaVerifier {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaVerifier {
    pub fn new() -> Self {
        Self {
            report: MediaReport::default(),
            depacketizer: RtpDepacketizer::default(),
            last_seq: None,
            last_ts: None,
            last_pcr: None,
            last_cc: BTreeMap::new(),
            video_pes_buf: Vec::new(),
            audio_pes_buf: Vec::new(),
            dump_file: None,
        }
    }

    pub fn with_dump_path(mut self, path: &Path) -> std::io::Result<Self> {
        self.dump_file = Some(File::create(path)?);
        Ok(self)
    }

    pub fn report(&self) -> &MediaReport {
        &self.report
    }

    pub fn finish(mut self) -> MediaReport {
        self.flush_video_pes();
        self.flush_audio_pes();
        if let Some(mut f) = self.dump_file.take()
            && f.flush().is_err()
        {
            self.report.dump_write_errors += 1;
        }
        self.report
    }

    /// Feed one raw UDP datagram containing an RTP (PT=33) MPEG-2 TS payload.
    pub fn push_datagram(&mut self, datagram: &[u8]) {
        self.report.rtp_packets += 1;
        self.report.rtp_bytes += datagram.len() as u64;

        let packet = match RtpPacket::parse(datagram) {
            Ok(packet) => packet,
            Err(_) => {
                self.report.rtp_parse_errors += 1;
                return;
            }
        };

        if packet.payload_type != MP2T_PAYLOAD_TYPE {
            self.report.rtp_wrong_payload_type += 1;
            return;
        }

        if let Some(prev) = self.last_seq {
            let expected = prev.wrapping_add(1);
            if packet.sequence != expected {
                let delta = packet.sequence.wrapping_sub(expected);
                self.report.rtp_sequence_gaps += 1;
                if delta < 0x8000 {
                    self.report.rtp_packets_lost += u64::from(delta);
                }
            }
        }
        self.last_seq = Some(packet.sequence);

        if let Some(prev_ts) = self.last_ts {
            let forward = packet.timestamp.wrapping_sub(prev_ts);
            if forward >= 0x8000_0000 {
                self.report.rtp_timestamp_regressions += 1;
            }
        }
        self.last_ts = Some(packet.timestamp);

        let ts_bytes = match self.depacketizer.push_ts(&packet) {
            Ok(bytes) => bytes,
            Err(_) => {
                self.report.ts_sync_errors += 1;
                return;
            }
        };

        if let Some(file) = self.dump_file.as_mut()
            && file.write_all(&ts_bytes).is_err()
        {
            self.report.dump_write_errors += 1;
        }

        for chunk in ts_bytes.chunks_exact(TS_PACKET_LEN) {
            self.inspect_ts_packet(chunk);
        }
    }

    fn inspect_ts_packet(&mut self, pkt: &[u8]) {
        self.report.ts_packets += 1;
        if pkt[0] != 0x47 {
            self.report.ts_sync_errors += 1;
            return;
        }

        let pusi = (pkt[1] & 0x40) != 0;
        let pid = u16::from(pkt[1] & 0x1f) << 8 | u16::from(pkt[2]);
        let afc = (pkt[3] >> 4) & 0x03;
        let cc = pkt[3] & 0x0f;
        let has_adaptation = (afc & 0x02) != 0;
        let has_payload = (afc & 0x01) != 0;

        // ISO/IEC 13818-1: continuity counter increments only for payload-bearing
        // packets (null PID 0x1fff is exempt). A single duplicate packet with the
        // same CC is also valid for retransmission.
        if pid != 0x1fff
            && has_payload
            && let Some(prev_cc) = self.last_cc.insert(pid, cc)
        {
            let expected = (prev_cc + 1) & 0x0f;
            if cc != expected && cc != prev_cc {
                self.report.ts_cc_errors += 1;
            }
        }

        let mut offset = 4usize;
        if has_adaptation {
            let af_len = pkt[4] as usize;
            if offset + 1 + af_len > TS_PACKET_LEN {
                self.report.ts_sync_errors += 1;
                return;
            }
            if af_len >= 7 && (pkt[5] & 0x10) != 0 {
                // PCR base (33 bits, 90 kHz).
                let pcr_base = (u64::from(pkt[6]) << 25)
                    | (u64::from(pkt[7]) << 17)
                    | (u64::from(pkt[8]) << 9)
                    | (u64::from(pkt[9]) << 1)
                    | (u64::from(pkt[10]) >> 7);
                self.report.pcr_count += 1;
                if let Some(prev) = self.last_pcr
                    && pcr_base < prev
                    && prev - pcr_base < (1u64 << 32)
                {
                    self.report.pcr_regressions += 1;
                }
                self.last_pcr = Some(pcr_base);
            }
            offset += 1 + af_len;
        }

        if !has_payload || offset >= TS_PACKET_LEN {
            return;
        }
        let payload = &pkt[offset..];

        if pid == 0x0000 {
            self.report.pat_packets += 1;
            if pusi && let Some(pmt_pid) = parse_pat_pmt_pid(payload) {
                self.report.pmt_pid = Some(pmt_pid);
            }
        } else if Some(pid) == self.report.pmt_pid {
            self.report.pmt_packets += 1;
            if pusi {
                let (video_pid, audio_pid) = parse_pmt_streams(payload);
                if video_pid.is_some() {
                    self.report.video_pid = video_pid;
                }
                if audio_pid.is_some() {
                    self.report.audio_pid = audio_pid;
                }
            }
        } else if Some(pid) == self.report.video_pid {
            self.report.video_ts_packets += 1;
            if pusi && !self.video_pes_buf.is_empty() {
                self.flush_video_pes();
            }
            self.video_pes_buf.extend_from_slice(payload);
        } else if Some(pid) == self.report.audio_pid {
            self.report.audio_ts_packets += 1;
            if pusi && !self.audio_pes_buf.is_empty() {
                self.flush_audio_pes();
            }
            self.audio_pes_buf.extend_from_slice(payload);
        }
    }

    fn flush_video_pes(&mut self) {
        if let Some(es) = strip_pes_header(&self.video_pes_buf) {
            scan_h264_nals(es, &mut self.report);
        }
        self.video_pes_buf.clear();
    }

    fn flush_audio_pes(&mut self) {
        if let Some(es) = strip_pes_header(&self.audio_pes_buf) {
            self.report.aac_adts_frames += count_adts_frames(es);
        }
        self.audio_pes_buf.clear();
    }
}

fn parse_psi_section(payload: &[u8]) -> Option<&[u8]> {
    if payload.is_empty() {
        return None;
    }
    let pointer = payload[0] as usize;
    let start = 1 + pointer;
    if start + 3 > payload.len() {
        return None;
    }
    let section_len = usize::from(payload[start + 1] & 0x0f) << 8 | usize::from(payload[start + 2]);
    let end = start + 3 + section_len;
    if end > payload.len() || section_len < 4 {
        return None;
    }
    Some(&payload[start..end])
}

fn parse_pat_pmt_pid(payload: &[u8]) -> Option<u16> {
    let sec = parse_psi_section(payload)?;
    if sec[0] != 0x00 || sec.len() < 12 {
        return None;
    }
    let entries = &sec[8..sec.len() - 4];
    for entry in entries.chunks_exact(4) {
        let program_num = u16::from(entry[0]) << 8 | u16::from(entry[1]);
        if program_num != 0 {
            return Some(u16::from(entry[2] & 0x1f) << 8 | u16::from(entry[3]));
        }
    }
    None
}

fn parse_pmt_streams(payload: &[u8]) -> (Option<u16>, Option<u16>) {
    let Some(sec) = parse_psi_section(payload) else {
        return (None, None);
    };
    if sec[0] != 0x02 || sec.len() < 16 {
        return (None, None);
    }
    let program_info_len = usize::from(sec[10] & 0x0f) << 8 | usize::from(sec[11]);
    let mut pos = 12 + program_info_len;
    let end = sec.len() - 4;
    let mut video_pid = None;
    let mut audio_pid = None;

    while pos + 5 <= end {
        let stream_type = sec[pos];
        let elem_pid = u16::from(sec[pos + 1] & 0x1f) << 8 | u16::from(sec[pos + 2]);
        let es_info_len = usize::from(sec[pos + 3] & 0x0f) << 8 | usize::from(sec[pos + 4]);
        match stream_type {
            0x1b => video_pid = Some(elem_pid),
            0x0f => audio_pid = Some(elem_pid),
            _ => {}
        }
        pos += 5 + es_info_len;
    }
    (video_pid, audio_pid)
}

fn strip_pes_header(pes: &[u8]) -> Option<&[u8]> {
    if pes.len() < 9 || pes[0] != 0x00 || pes[1] != 0x00 || pes[2] != 0x01 {
        return None;
    }
    let header_data_len = pes[8] as usize;
    let start = 9 + header_data_len;
    if start >= pes.len() {
        return None;
    }
    Some(&pes[start..])
}

fn scan_h264_nals(es: &[u8], report: &mut MediaReport) {
    let mut i = 0usize;
    while i + 3 < es.len() {
        let prefix = if i + 4 <= es.len() && es[i..i + 4] == [0x00, 0x00, 0x00, 0x01] {
            4
        } else if es[i..i + 3] == [0x00, 0x00, 0x01] {
            3
        } else {
            i += 1;
            continue;
        };
        let nal_idx = i + prefix;
        if nal_idx < es.len() {
            match es[nal_idx] & 0x1f {
                7 => report.h264_sps += 1,
                8 => report.h264_pps += 1,
                5 => {
                    if report.h264_idr == 0 && report.h264_sps > 0 && report.h264_pps > 0 {
                        report.first_idr_had_sps_pps = true;
                    }
                    report.h264_idr += 1;
                }
                1 => report.h264_non_idr += 1,
                _ => {}
            }
        }
        i = nal_idx + 1;
    }
}

fn count_adts_frames(es: &[u8]) -> u64 {
    let mut count = 0u64;
    let mut i = 0usize;
    while i + 7 <= es.len() {
        if es[i] == 0xff && (es[i + 1] & 0xf0) == 0xf0 {
            let frame_len = (usize::from(es[i + 3] & 0x03) << 11)
                | (usize::from(es[i + 4]) << 3)
                | (usize::from(es[i + 5]) >> 5);
            if frame_len >= 7 && i + frame_len <= es.len() {
                count += 1;
                i += frame_len;
                continue;
            }
        }
        i += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_pat_section_does_not_panic() {
        // pointer_field = 0, table_id = 0x00 (PAT), section_length = 4 (7 bytes total < 12)
        let payload = [0x00, 0x00, 0xb0, 0x04, 0x00, 0x01, 0xc1, 0x00];
        assert_eq!(parse_pat_pmt_pid(&payload), None);
    }
}
