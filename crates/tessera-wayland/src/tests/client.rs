//! Synchronous peer for tests that drive both sides of a private Wayland connection.

use super::Server;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use wayland_client::protocol::{wl_callback, wl_registry};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};

#[derive(Default)]
pub(super) struct Peer {
    pub(super) globals: Vec<(u32, String, u32)>,
    pub(super) configures: Vec<(u32, u32, u32)>,
    pub(super) closed: bool,
    pub(super) osds: Vec<(u32, String, String, i32, u32)>,
    pub(super) retired: u32,
    pub(super) others: u32,
    pub(super) pings: Vec<u32>,
    pub(super) feedback: super::dmabuf_server::Feedback,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Peer {
    fn event(
        state: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            state.globals.push((name, interface, version));
        }
    }
}

impl Dispatch<wl_callback::WlCallback, Arc<AtomicBool>> for Peer {
    fn event(
        _: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        done: &Arc<AtomicBool>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        done.store(true, Ordering::SeqCst);
    }
}

pub(super) struct Client {
    connection: Connection,
    pub(super) queue: EventQueue<Peer>,
    pub(super) peer: Peer,
    pub(super) registry: wl_registry::WlRegistry,
}

impl Client {
    pub(super) fn new(server: &mut Server, stream: std::os::unix::net::UnixStream) -> Client {
        let connection = Connection::from_socket(stream).unwrap();
        let queue = connection.new_event_queue();
        let registry = connection.display().get_registry(&queue.handle(), ());
        let mut client = Client {
            connection,
            queue,
            peer: Peer::default(),
            registry,
        };
        assert!(client.roundtrip(server), "initial registry sync");
        client
    }

    /// Flush, let the server dispatch, and read back until a sync completes.
    pub(super) fn roundtrip(&mut self, server: &mut Server) -> bool {
        let done = Arc::new(AtomicBool::new(false));
        self.connection
            .display()
            .sync(&self.queue.handle(), Arc::clone(&done));
        for _ in 0..200 {
            if self.connection.flush().is_err() {
                return false;
            }
            server.dispatch();
            if let Some(guard) = self.connection.prepare_read()
                && let Err(error) = guard.read()
                && !matches!(
                    error,
                    wayland_client::backend::WaylandError::Io(ref io)
                        if io.kind() == std::io::ErrorKind::WouldBlock
                )
            {
                return false;
            }
            if self.queue.dispatch_pending(&mut self.peer).is_err() {
                return false;
            }
            if done.load(Ordering::SeqCst) {
                return true;
            }
        }
        false
    }

    pub(super) fn global(&self, interface: &str) -> Option<(u32, u32)> {
        self.peer
            .globals
            .iter()
            .find(|(_, name, _)| name == interface)
            .map(|(name, _, version)| (*name, *version))
    }

    pub(super) fn bind<I: Proxy + 'static>(&self, interface: &str) -> I
    where
        Peer: Dispatch<I, ()>,
    {
        let (name, version) = self.global(interface).expect(interface);
        self.registry.bind::<I, (), Peer>(
            name,
            version.min(I::interface().version),
            &self.queue.handle(),
            (),
        )
    }

    /// Whether the server has closed this connection.
    pub(super) fn disconnected(&mut self, server: &mut Server) -> bool {
        !self.roundtrip(server)
    }
}
