//! Wayland selection ownership and asynchronous clipboard transfers.
use super::*;

impl App {
    pub(super) fn clipboard_event(&mut self, event: clipboard::HostEvent) {
        match event {
            clipboard::HostEvent::Paste => self.paste_from_clipboard(),
            clipboard::HostEvent::Copy(text) => self.set_clipboard_text(text),
        }
    }

    fn set_clipboard_text(&mut self, text: String) {
        let (Some(manager), Some(device)) =
            (self.data_device_manager.as_ref(), self.data_device.as_ref())
        else {
            log::warn!("settings: this seat has no clipboard device");
            return;
        };
        if self.input_serial == 0 {
            log::warn!("settings: no seat serial yet; cannot own the clipboard");
            return;
        }
        let source = manager.create_data_source(&self.qh, ());
        for mime in clipboard::TEXT_MIME_TYPES {
            source.offer(mime.to_string());
        }
        if let Some(previous) = self._copy_source.take() {
            previous.destroy();
        }
        device.set_selection(Some(&source), self.input_serial);
        self._copy_source = Some(source);
        self.copy_text = Some(text);
    }

    fn paste_from_clipboard(&mut self) {
        let Some(offer_id) = self.selection_offer.as_ref() else {
            log::debug!("settings: paste requested with no selection offer");
            return;
        };
        let Some((offer, mimes)) = self.offers.get(offer_id) else {
            log::debug!("settings: paste requested with no selection offer");
            return;
        };
        let mime = {
            let guard = mimes.lock().unwrap_or_else(|e| e.into_inner());
            clipboard::pick_text_mime(&guard)
        };
        let Some(mime) = mime else {
            log::warn!("settings: the clipboard offers no text MIME type");
            return;
        };
        log::debug!("settings: reading clipboard as {mime}");
        match pipe_pair() {
            Ok((read_fd, write_fd)) => {
                use std::os::fd::AsFd;
                offer.receive(mime, write_fd.as_fd());
                clipboard::spawn_read(read_fd, self.clipboard_reads.clone());
            }
            Err(error) => log::warn!("settings: could not read the clipboard: {error}"),
        }
    }

    pub(super) fn clipboard_read(&mut self, done: clipboard::ReadFinished) {
        match done.0 {
            Some(text) => {
                log::debug!("settings: pasting {} clipboard bytes", text.len());
                if let Some(surface) = &mut self.surface {
                    surface.paste(&text);
                    self.frames.immediate = true;
                }
            }
            None => log::debug!("settings: clipboard read produced no text"),
        }
    }
}

wayland_client::delegate_noop!(App: ignore WlDataDeviceManager);

impl Dispatch<WlDataDevice, ()> for App {
    fn event(
        app: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { id } => {
                let mimes = Arc::new(Mutex::new(Vec::new()));
                app.offers.insert(id.id(), (id, mimes));
            }
            wl_data_device::Event::Selection { id } => {
                let keep = id.map(|o| o.id());
                let stale: Vec<_> = app
                    .offers
                    .keys()
                    .filter(|key| keep.as_ref() != Some(*key))
                    .cloned()
                    .collect();
                for key in stale {
                    if let Some((offer, _)) = app.offers.remove(&key) {
                        offer.destroy();
                    }
                }
                app.selection_offer = keep;
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(App, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, Arc::new(Mutex::new(Vec::new()))),
    ]);
}

impl Dispatch<WlDataOffer, Arc<Mutex<Vec<String>>>> for App {
    fn event(
        app: &mut Self,
        offer: &WlDataOffer,
        event: wl_data_offer::Event,
        mimes: &Arc<Mutex<Vec<String>>>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            if let Some((_, stored)) = app.offers.get(&offer.id()) {
                stored
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(mime_type);
            } else {
                mimes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(mime_type);
            }
        }
    }
}

impl Dispatch<WlDataSource, ()> for App {
    fn event(
        app: &mut Self,
        source: &WlDataSource,
        event: wl_data_source::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                if !app
                    ._copy_source
                    .as_ref()
                    .is_some_and(|current| current == source)
                    || !clipboard::is_supported_text_mime(&mime_type)
                {
                    return;
                }
                if let Some(text) = &app.copy_text {
                    clipboard::spawn_write(fd, text.clone());
                }
            }
            wl_data_source::Event::Cancelled => {
                if app
                    ._copy_source
                    .as_ref()
                    .is_some_and(|current| current == source)
                {
                    app._copy_source = None;
                    app.copy_text = None;
                }
                source.destroy();
            }
            _ => {}
        }
    }
}
