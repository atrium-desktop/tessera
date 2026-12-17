//! Drift-safe physical gamepad/joystick activity monitor.
//!
//! Gamepads are read directly by games over evdev/jsdev and never pass through
//! libinput or the Wayland compositor. Watching `/dev/input/js*` here treats
//! deliberate button presses and beyond-deadzone stick deflections as user
//! activity (via the compositor's lock-gated `SimulateUserActivity` IPC) so
//! gamepad-only games never blank mid-play, while an idle/abandoned game still
//! times out and locks normally.

use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::screensaver::BridgeEvent;

const JS_EVENT_BUTTON: u8 = 0x01;
const JS_EVENT_AXIS: u8 = 0x02;
const JS_EVENT_INIT: u8 = 0x80;

/// Minimum axis travel (out of -32768..=32767, ~12.5% of half-range) required
/// to count as intentional input rather than analog stick drift.
const AXIS_DEADZONE: i32 = 4096;
/// Rate-limit activity notifications; idle stages are measured in minutes.
const ACTIVITY_COOLDOWN: Duration = Duration::from_secs(5);
/// How often to scan `/dev/input` for newly attached `js*` devices.
const RESCAN_INTERVAL: Duration = Duration::from_secs(2);
const INPUT_DIR: &str = "/dev/input";

/// Linux `struct js_event` (8 bytes, native endian).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct JsEvent {
    time: u32,
    value: i16,
    kind: u8,
    number: u8,
}

impl JsEvent {
    fn from_bytes(bytes: [u8; 8]) -> Self {
        Self {
            time: u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            value: i16::from_ne_bytes([bytes[4], bytes[5]]),
            kind: bytes[6],
            number: bytes[7],
        }
    }
}

/// Per-device baseline tracker that filters synthetic init packets and stick
/// drift below [`AXIS_DEADZONE`].
#[derive(Debug, Default)]
struct DeviceTracker {
    axis_baselines: HashMap<u8, i16>,
}

impl DeviceTracker {
    fn observe(&mut self, event: JsEvent) -> bool {
        if event.kind & JS_EVENT_INIT != 0 {
            if (event.kind & !JS_EVENT_INIT) == JS_EVENT_AXIS {
                self.axis_baselines.insert(event.number, event.value);
            }
            return false;
        }
        match event.kind {
            JS_EVENT_BUTTON => true,
            JS_EVENT_AXIS => match self.axis_baselines.get_mut(&event.number) {
                Some(baseline) => {
                    let delta = (i32::from(event.value) - i32::from(*baseline)).abs();
                    if delta >= AXIS_DEADZONE {
                        *baseline = event.value;
                        true
                    } else {
                        false
                    }
                }
                None => {
                    self.axis_baselines.insert(event.number, event.value);
                    false
                }
            },
            _ => false,
        }
    }
}

struct OpenDevice {
    file: File,
    tracker: DeviceTracker,
}

fn is_joystick_device(name: &std::ffi::OsStr) -> bool {
    let Some(text) = name.to_str() else {
        return false;
    };
    let Some(suffix) = text.strip_prefix("js") else {
        return false;
    };
    !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
}

fn discover_devices(dir: &Path, open: &mut BTreeMap<PathBuf, OpenDevice>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !is_joystick_device(&entry.file_name()) {
            continue;
        }
        let path = entry.path();
        if open.contains_key(&path) {
            continue;
        }
        match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&path)
        {
            Ok(file) => {
                log::info!("idle: monitoring gamepad activity on {}", path.display());
                open.insert(
                    path,
                    OpenDevice {
                        file,
                        tracker: DeviceTracker::default(),
                    },
                );
            }
            Err(error) => {
                log::debug!("idle: could not open {}: {error}", path.display());
            }
        }
    }
}

fn drain_device(device: &mut OpenDevice) -> Result<bool, std::io::Error> {
    let mut active = false;
    let mut buf = [0u8; 8];
    loop {
        match device.file.read(&mut buf) {
            Ok(8) => {
                if device.tracker.observe(JsEvent::from_bytes(buf)) {
                    active = true;
                }
            }
            Ok(0) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "joystick closed",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(active),
            Err(error) => return Err(error),
        }
    }
}

pub fn spawn(events: Sender<BridgeEvent>) {
    let _ = std::thread::Builder::new()
        .name("tessera-idle-gamepad".into())
        .spawn(move || {
            let input_dir = Path::new(INPUT_DIR);
            let mut devices: BTreeMap<PathBuf, OpenDevice> = BTreeMap::new();
            let mut last_scan = Instant::now() - RESCAN_INTERVAL;
            let mut last_reported: Option<Instant> = None;

            loop {
                let now = Instant::now();
                if now.duration_since(last_scan) >= RESCAN_INTERVAL {
                    discover_devices(input_dir, &mut devices);
                    last_scan = now;
                }
                if devices.is_empty() {
                    std::thread::sleep(RESCAN_INTERVAL);
                    continue;
                }

                let paths: Vec<PathBuf> = devices.keys().cloned().collect();
                let mut poll_fds: Vec<libc::pollfd> = paths
                    .iter()
                    .map(|path| libc::pollfd {
                        fd: devices[path].file.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    })
                    .collect();

                let ret = unsafe {
                    libc::poll(
                        poll_fds.as_mut_ptr(),
                        poll_fds.len() as libc::nfds_t,
                        RESCAN_INTERVAL.as_millis() as i32,
                    )
                };
                if ret < 0 {
                    let error = std::io::Error::last_os_error();
                    if error.kind() != std::io::ErrorKind::Interrupted {
                        log::warn!("idle: gamepad poll failed: {error}");
                        std::thread::sleep(RESCAN_INTERVAL);
                    }
                    continue;
                }
                if ret == 0 {
                    continue;
                }

                let mut had_activity = false;
                let mut disconnected = Vec::new();
                for (path, pfd) in paths.iter().zip(&poll_fds) {
                    if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                        disconnected.push(path.clone());
                        continue;
                    }
                    if pfd.revents & libc::POLLIN != 0
                        && let Some(device) = devices.get_mut(path)
                    {
                        match drain_device(device) {
                            Ok(active) => had_activity |= active,
                            Err(_) => disconnected.push(path.clone()),
                        }
                    }
                }
                for path in disconnected {
                    log::info!("idle: gamepad disconnected: {}", path.display());
                    devices.remove(&path);
                }

                if had_activity {
                    let now = Instant::now();
                    let ready = last_reported
                        .is_none_or(|prev| now.duration_since(prev) >= ACTIVITY_COOLDOWN);
                    if ready {
                        last_reported = Some(now);
                        if events.send(BridgeEvent::SimulateUserActivity).is_err() {
                            return;
                        }
                    }
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn js_bytes(time: u32, value: i16, kind: u8, number: u8) -> [u8; 8] {
        let mut out = [0u8; 8];
        out[0..4].copy_from_slice(&time.to_ne_bytes());
        out[4..6].copy_from_slice(&value.to_ne_bytes());
        out[6] = kind;
        out[7] = number;
        out
    }

    #[test]
    fn js_event_decodes_native_endian_bytes() {
        let event = JsEvent::from_bytes(js_bytes(1234, -12000, JS_EVENT_AXIS, 3));
        assert_eq!(
            event,
            JsEvent {
                time: 1234,
                value: -12000,
                kind: JS_EVENT_AXIS,
                number: 3,
            }
        );
    }

    #[test]
    fn init_events_seed_axis_baselines_without_triggering_activity() {
        let mut tracker = DeviceTracker::default();
        assert!(!tracker.observe(JsEvent {
            time: 0,
            value: 1,
            kind: JS_EVENT_BUTTON | JS_EVENT_INIT,
            number: 0,
        }));
        assert!(!tracker.observe(JsEvent {
            time: 0,
            value: 500,
            kind: JS_EVENT_AXIS | JS_EVENT_INIT,
            number: 1,
        }));
        assert_eq!(tracker.axis_baselines.get(&1), Some(&500));
    }

    #[test]
    fn axis_drift_within_deadzone_is_ignored_while_real_deflection_triggers() {
        let mut tracker = DeviceTracker::default();
        // Seed baseline at 0.
        assert!(!tracker.observe(JsEvent {
            time: 0,
            value: 0,
            kind: JS_EVENT_AXIS | JS_EVENT_INIT,
            number: 0,
        }));
        // Small jitter/drift stays below deadzone.
        assert!(!tracker.observe(JsEvent {
            time: 10,
            value: 1200,
            kind: JS_EVENT_AXIS,
            number: 0,
        }));
        assert!(!tracker.observe(JsEvent {
            time: 20,
            value: -3000,
            kind: JS_EVENT_AXIS,
            number: 0,
        }));
        // Deliberate push beyond deadzone triggers and updates baseline.
        assert!(tracker.observe(JsEvent {
            time: 30,
            value: 5000,
            kind: JS_EVENT_AXIS,
            number: 0,
        }));
        // Drift around the new resting value stays quiet.
        assert!(!tracker.observe(JsEvent {
            time: 40,
            value: 6000,
            kind: JS_EVENT_AXIS,
            number: 0,
        }));
        // Returning to center is another real motion.
        assert!(tracker.observe(JsEvent {
            time: 50,
            value: 0,
            kind: JS_EVENT_AXIS,
            number: 0,
        }));
    }

    #[test]
    fn button_events_always_trigger_activity() {
        let mut tracker = DeviceTracker::default();
        assert!(tracker.observe(JsEvent {
            time: 1,
            value: 1,
            kind: JS_EVENT_BUTTON,
            number: 0,
        }));
        assert!(tracker.observe(JsEvent {
            time: 2,
            value: 0,
            kind: JS_EVENT_BUTTON,
            number: 0,
        }));
    }

    #[test]
    fn joystick_device_name_filter_accepts_only_js_digits() {
        use std::ffi::OsStr;
        assert!(is_joystick_device(OsStr::new("js0")));
        assert!(is_joystick_device(OsStr::new("js12")));
        assert!(!is_joystick_device(OsStr::new("js")));
        assert!(!is_joystick_device(OsStr::new("event0")));
        assert!(!is_joystick_device(OsStr::new("js0a")));
    }
}
