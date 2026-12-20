//! UDP RTP media transmission.
//!
//! A WFD source transmits RTP packets carrying MPEG-2 Transport Stream packets over
//! UDP to the sink's advertised RTP port.

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::net::{self, SendFlags, sockopt};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

/// A UDP RTP packet transmitter.
#[derive(Debug)]
pub struct UdpMediaSender {
    socket: UdpSocket,
    target: SocketAddr,
    packets_sent: u64,
    bytes_sent: u64,
}

impl UdpMediaSender {
    /// Bind an ephemeral UDP socket on any available interface (`0.0.0.0:0` or `[::]:0`)
    /// targeting `target`.
    pub fn bind_ephemeral(target: SocketAddr) -> io::Result<Self> {
        let ip = if target.is_ipv4() {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        } else {
            IpAddr::V6(Ipv6Addr::UNSPECIFIED)
        };
        Self::bind_at(SocketAddr::new(ip, 0), target)
    }

    /// Bind the media socket to an exact address. The source uses the local
    /// address of the accepted RTSP connection and the `server_port` it
    /// advertised in the `SETUP` response, so a sink that filters RTP by source
    /// port receives the stream.
    pub fn bind_at(bind: SocketAddr, target: SocketAddr) -> io::Result<Self> {
        let socket = UdpSocket::bind(bind)?;
        Ok(Self {
            socket,
            target,
            packets_sent: 0,
            bytes_sent: 0,
        })
    }

    /// Construct a sender from an already-bound socket and target.
    pub fn new(socket: UdpSocket, target: SocketAddr) -> Self {
        Self {
            socket,
            target,
            packets_sent: 0,
            bytes_sent: 0,
        }
    }

    /// Local socket address.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// Target destination address.
    pub fn target_addr(&self) -> SocketAddr {
        self.target
    }

    /// Total RTP packets sent through this transmitter.
    pub fn packets_sent(&self) -> u64 {
        self.packets_sent
    }

    /// RFC 3550 sender counters wrap at 32 bits. This sender uses a fixed
    /// RTP header without CSRCs, extensions or padding on every TS packet.
    pub(super) fn sender_counts(&self) -> (u32, u32) {
        let headers = self.packets_sent * crate::wfd::rtp::RTP_HEADER_LEN as u64;
        (
            self.packets_sent as u32,
            self.bytes_sent.saturating_sub(headers) as u32,
        )
    }

    /// Total bytes sent through this transmitter.
    pub fn bytes_sent(&self) -> u64 {
        self.bytes_sent
    }

    /// Size only the live RTP socket. Linux doubles SO_SNDBUF for packet
    /// accounting. Never enlarge the inherited queue or treat memory as
    /// measured latency. A small floor allows several MTU-sized packets.
    pub(crate) fn limit_live_queue(&self, peak_kbps: u32) {
        let Ok(current) = sockopt::socket_send_buffer_size(&self.socket) else {
            return;
        };
        let requested = send_buffer_request(peak_kbps);
        if requested * 2 < current
            && let Err(e) = sockopt::set_socket_send_buffer_size(&self.socket, requested)
        {
            log::warn!("cast: could not limit RTP socket queue: {e}");
        }
    }

    /// Linux datagram POLLOUT is a local low-water indication. It says
    /// nothing about acknowledgement or display at the receiver.
    pub(super) fn writable(&self) -> io::Result<bool> {
        let mut fds = [PollFd::new(&self.socket, PollFlags::OUT)];
        poll(&mut fds, Some(&Timespec::default()))?;
        // On an error let the next send surface the socket's own reason.
        Ok(!fds[0].revents().is_empty())
    }

    /// Request the Wi-Fi video access category (RFC 8325). The driver
    /// can ignore this hint. Leave non-media sockets and system policy alone.
    pub(super) fn configure_live_video(&self) {
        const AF41: u8 = 34 << 2;
        if self.target.is_ipv4()
            && let Err(err) = sockopt::set_ip_tos(&self.socket, AF41)
        {
            log::debug!("cast: video traffic class unavailable: {err}");
        }
        log::debug!(
            "cast: RTP send buffer={:?} tos={:?}",
            sockopt::socket_send_buffer_size(&self.socket),
            sockopt::ip_tos(&self.socket)
        );
    }

    pub(super) fn try_send_rtp(&mut self, packet: &[u8]) -> io::Result<()> {
        self.send(packet, SendFlags::DONTWAIT)
    }

    /// Transmit one RTP datagram.
    pub fn send_rtp_packet(&mut self, packet: &[u8]) -> io::Result<()> {
        self.send(packet, SendFlags::empty())
    }

    fn send(&mut self, packet: &[u8], flags: SendFlags) -> io::Result<()> {
        let sent = net::sendto(&self.socket, packet, flags, &self.target)?;
        self.packets_sent += 1;
        self.bytes_sent += sent as u64;
        Ok(())
    }
}

// One eighth second at the configured video peak, before Linux accounting.
fn send_buffer_request(peak_kbps: u32) -> usize {
    ((u64::from(peak_kbps) * 125 / 8) as usize).max(16 * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_queue_tracks_peak_without_growing_the_default() {
        assert_eq!(send_buffer_request(250), 16384);
        assert_eq!(send_buffer_request(3000), 46875);
        let sender = UdpMediaSender::bind_ephemeral("127.0.0.1:9999".parse().unwrap()).unwrap();
        let original = sockopt::socket_send_buffer_size(&sender.socket).unwrap();
        sender.limit_live_queue(3000);
        let reduced = sockopt::socket_send_buffer_size(&sender.socket).unwrap();
        assert!(reduced <= original && reduced <= 93750);
        sender.limit_live_queue(20000);
        assert_eq!(
            sockopt::socket_send_buffer_size(&sender.socket).unwrap(),
            reduced
        );
        assert!(sender.writable().unwrap());
    }

    #[test]
    fn live_video_marks_only_the_media_socket_and_counts_success_once() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut sender = UdpMediaSender::bind_ephemeral(receiver.local_addr().unwrap()).unwrap();
        sender.configure_live_video();
        assert_eq!(sockopt::ip_tos(&sender.socket).unwrap(), 34 << 2);
        assert_eq!(sockopt::ip_tos(&receiver).unwrap(), 0);
        sender.try_send_rtp(b"rtp").unwrap();
        assert_eq!((sender.packets_sent(), sender.bytes_sent()), (1, 3));
    }

    #[test]
    fn sender_reports_exclude_headers_and_wrap_octets() {
        let mut sender = UdpMediaSender::bind_ephemeral("127.0.0.1:9999".parse().unwrap()).unwrap();
        sender.packets_sent = 2;
        sender.bytes_sent = (1u64 << 32) + 24 + 188;
        assert_eq!(sender.sender_counts(), (2, 188));
    }

    #[test]
    fn udp_sender_transmits_datagrams_and_tracks_stats() {
        let receiver = UdpSocket::bind("127.0.0.1:0").expect("bind receiver");
        let receiver_addr = receiver.local_addr().expect("receiver addr");

        let mut sender =
            UdpMediaSender::bind_ephemeral(receiver_addr).expect("bind ephemeral sender");
        assert_eq!(sender.packets_sent(), 0);
        assert_eq!(sender.bytes_sent(), 0);

        let payload = b"test rtp payload";
        sender.send_rtp_packet(payload).expect("send packet");

        assert_eq!(sender.packets_sent(), 1);
        assert_eq!(sender.bytes_sent(), payload.len() as u64);

        let mut buf = [0u8; 64];
        let (len, src) = receiver.recv_from(&mut buf).expect("recv");
        assert_eq!(&buf[..len], payload);
        assert_eq!(
            src.port(),
            sender.local_addr().expect("sender local addr").port()
        );
    }
}
