//! Shared xdg lifecycle and clock. Each client owns its presentation protocol.
use super::action::Action;
use super::*;
use std::io::{ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::time::Instant;
use wayland_client::EventQueue;

pub(super) struct Client {
    #[cfg(feature = "native")]
    pub globals: wayland_client::globals::GlobalList,
    #[cfg(feature = "native")]
    pub compositor: wl_compositor::WlCompositor,
    pub shm: wl_shm::WlShm,
    pub root: wl_surface::WlSurface,
    pub queue: EventQueue<State>,
    pub state: State,
}

impl Client {
    pub fn open(
        name: &str,
        (width, height): (i32, i32),
        fullscreen: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let conn = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();
        let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=1, ())?;
        let shm = globals.bind(&qh, 1..=1, ())?;
        let wm: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=1, ())?;
        let root = compositor.create_surface(&qh, ());
        let xdg = wm.get_xdg_surface(&root, &qh, ());
        let window = xdg.get_toplevel(&qh, ());
        window.set_app_id(format!("org.tessera.{name}"));
        window.set_title(format!("Tessera {name}"));
        if fullscreen {
            window.set_fullscreen(None);
        } else {
            window.set_min_size(width, height);
            window.set_max_size(width, height);
        }
        let mut state = State::default();
        root.commit();
        while !state.configured && !state.closed {
            queue.blocking_dispatch(&mut state)?;
        }
        if state.closed {
            return Err("closed before first configure".into());
        }
        Ok(Self {
            #[cfg(feature = "native")]
            globals,
            #[cfg(feature = "native")]
            compositor,
            shm,
            root,
            queue,
            state,
        })
    }

    pub fn drive(
        mut self,
        mut control: UnixStream,
        fps: u32,
        mut apply: impl FnMut(&mut Self, Action, u64) -> Result<(), Box<dyn Error>>,
    ) -> Result<(), Box<dyn Error>> {
        let period = Duration::from_secs_f64(1.0 / f64::from(fps));
        let mut deadline = Instant::now();
        let mut running = false;
        let mut serial = 0u64;
        while !self.state.closed {
            let timeout = if running {
                deadline
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_micros(1))
            } else {
                Duration::from_millis(200)
            };
            control.set_read_timeout(Some(timeout))?;
            let mut request = [0];
            let action = match control.read_exact(&mut request) {
                Ok(()) => Some(Action::try_from(request[0])?),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => None,
                Err(e) if e.kind() == ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(e.into()),
            };
            use Action::*;
            let frame = match action {
                Some(Quit) => break,
                Some(command @ (Frame | Play | Patch)) => {
                    if command == Patch && serial == 0 {
                        return Err("patch before mapping".into());
                    }
                    running = command == Play;
                    deadline = Instant::now();
                    Some(command)
                }
                Some(Serial) => None,
                Some(command) => {
                    if matches!(command, Pause | Remove) {
                        running = false;
                    }
                    apply(&mut self, command, serial)?;
                    None
                }
                None if running && Instant::now() >= deadline => Some(Frame),
                None => None,
            };
            if let Some(command) = frame {
                serial += 1;
                apply(&mut self, command, serial)?;
                deadline = (deadline + period).max(Instant::now());
            }
            self.queue.roundtrip(&mut self.state)?;
            if action.is_some() {
                control.write_all(&serial.to_be_bytes())?;
            }
        }
        Ok(())
    }
}
