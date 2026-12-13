//! Publish small, user-requested text selections. Each source owns its own
//! payload until cancellation. The panel never reads another client's offer.
use std::io::Write;
use std::os::fd::AsRawFd;
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::GlobalList,
    protocol::{
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::WlDataDeviceManager,
        wl_data_offer::WlDataOffer,
        wl_data_source::{self, WlDataSource},
        wl_seat::WlSeat,
    },
};

use crate::app::App;

const MIME: [&str; 3] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"];

pub(crate) struct Clipboard {
    manager: WlDataDeviceManager,
    device: WlDataDevice,
}

impl Clipboard {
    pub fn new(globals: &GlobalList, seat: &WlSeat, qh: &QueueHandle<App>) -> Option<Self> {
        let manager: WlDataDeviceManager = globals.bind(qh, 1..=3, ()).ok()?;
        let device = manager.get_data_device(seat, qh, ());
        Some(Self { manager, device })
    }

    pub fn copy(&self, qh: &QueueHandle<App>, serial: u32, text: String) {
        let source = self.manager.create_data_source(qh, text);
        for mime in MIME {
            source.offer(mime.to_owned());
        }
        self.device.set_selection(Some(&source), serial);
    }
}

wayland_client::delegate_noop!(App: ignore WlDataDeviceManager);
wayland_client::delegate_noop!(App: ignore WlDataOffer);

impl Dispatch<WlDataDevice, ()> for App {
    fn event(
        _: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_device::Event::DataOffer { id } = event {
            id.destroy();
        }
    }
    wayland_client::event_created_child!(App, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataSource, String> for App {
    fn event(
        _: &mut Self,
        source: &WlDataSource,
        event: wl_data_source::Event,
        text: &String,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Cancelled => source.destroy(),
            wl_data_source::Event::Send { mime_type, fd } if MIME.contains(&mime_type.as_str()) => {
                // Calculation results fit in PIPE_BUF. Never let a stalled
                // recipient block the panel event loop.
                let raw = fd.as_raw_fd();
                // SAFETY: fd owns raw throughout both fcntl calls.
                unsafe {
                    let flags = libc::fcntl(raw, libc::F_GETFL);
                    if flags < 0 || libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
                        return;
                    }
                }
                if let Err(error) = std::fs::File::from(fd).write_all(text.as_bytes()) {
                    log::debug!("shell clipboard transfer failed: {error}");
                }
            }
            _ => {}
        }
    }
}
