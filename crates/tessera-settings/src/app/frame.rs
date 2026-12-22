//! Frame scheduling and opt-in CPU-side timings for the Wayland renderer.
use super::*;

pub(super) struct Schedule {
    last_frame: Instant,
    pub(super) immediate: bool,
    continuous: bool,
    pub(super) animating: bool,
    tracing: bool,
    first_input: Option<Instant>,
}

impl Schedule {
    pub(super) fn new() -> Self {
        Self {
            last_frame: Instant::now(),
            immediate: true,
            continuous: false,
            animating: false,
            tracing: std::env::var_os("TESSERA_SETTINGS_TRACE_FRAMES").as_deref()
                == Some(std::ffi::OsStr::new("1")),
            first_input: None,
        }
    }

    pub(super) fn discrete_input(&mut self) {
        self.start_input();
        self.immediate = true;
    }

    pub(super) fn continuous_input(&mut self) {
        self.start_input();
        self.continuous = true;
    }

    fn start_input(&mut self) {
        if self.tracing {
            self.first_input.get_or_insert_with(Instant::now);
        }
    }

    fn due(&self, waiting: bool, caret: Option<Duration>) -> bool {
        self.immediate
            || (!waiting
                && (self.continuous
                    || self.animating
                    || caret.is_some_and(|delay| delay.as_millis() == 0)))
    }

    fn finish(&mut self, animating: bool) {
        self.immediate = false;
        self.continuous = false;
        self.animating = animating;
    }

    fn begin_trace(&mut self, now: Instant) -> Trace {
        Trace {
            start: self.tracing.then_some(now),
            input: self.first_input.take(),
            ..Default::default()
        }
    }
}

/// Times are measured on the client CPU. Present returning does not imply
/// that the compositor has scanned out the buffer.
#[derive(Default)]
pub(super) struct Trace {
    start: Option<Instant>,
    input: Option<Instant>,
    pub(super) built: Option<Instant>,
    pub(super) acquired: Option<Instant>,
    pub(super) recorded: Option<Instant>,
    pub(super) submitted: Option<Instant>,
}

impl Trace {
    pub(super) fn mark(&self) -> Option<Instant> {
        self.start.map(|_| Instant::now())
    }

    fn report(&self, page: &str) {
        let (Some(start), Some(built)) = (self.start, self.built) else {
            return;
        };
        let end = Instant::now();
        let us = |a: Instant, b: Instant| (b - a).as_micros();
        let queue = self.input.map_or(-1, |input| us(input, start) as i64);
        let acquired = self.acquired.unwrap_or(built);
        let recorded = self.recorded.unwrap_or(acquired);
        let submitted = self.submitted.unwrap_or(recorded);
        eprintln!(
            "settings-frame page={page} presented={} queue_us={queue} build_us={} acquire_us={} record_us={} submit_us={} present_us={} total_us={}",
            self.submitted.is_some(),
            us(start, built),
            us(built, acquired),
            us(acquired, recorded),
            us(recorded, submitted),
            self.submitted.map_or(0, |time| us(time, end)),
            us(start, end)
        );
    }
}

impl App {
    pub(super) fn reconfigure(&mut self, size: (u32, u32), scale_120: u32) {
        let start = self.frames.tracing.then(Instant::now);
        let scale = scale_120 as f32 / 120.;
        if let Some(viewport) = &self.viewport {
            viewport.set_destination(size.0 as i32, size.1 as i32);
        } else {
            self.wl_surface
                .set_buffer_scale(scale_120.div_ceil(120) as i32);
        }
        let result = match &mut self.surface {
            Some(surface) => surface.resize(size, scale),
            None => self
                .graphics
                .create_surface(
                    &self.connection,
                    &self.wl_surface,
                    size,
                    scale,
                    self.clipboard_host.as_user_data(),
                )
                .map(|surface| {
                    self.surface = Some(surface);
                }),
        };
        if let Some(start) = start {
            eprintln!(
                "settings-surface width={} height={} scale_120={scale_120} configure_us={}",
                size.0,
                size.1,
                start.elapsed().as_micros()
            );
        }
        if let Err(error) = result {
            self.fail(format!("render surface: {error}"));
        }
        self.frames.immediate = true;
    }

    pub(super) fn idle_timeout(&self) -> Option<Duration> {
        let caret = (self.frame_callback.is_none() && self.surface.as_ref()?.caret_live())
            .then(|| Duration::from_millis(100).saturating_sub(self.frames.last_frame.elapsed()));
        let wallpaper = (self.frame_callback.is_none())
            .then(|| self.surface.as_ref()?.panels.wallpaper_wakeup())
            .flatten();
        match (caret, wallpaper) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(v), None) | (None, Some(v)) => Some(v),
            (None, None) => None,
        }
    }

    pub(super) fn should_render(&self) -> bool {
        // Presses, key events, resizes and backend updates are immediate.
        // Coalesce continuous input until the last commit's frame callback.
        self.frames
            .due(self.frame_callback.is_some(), self.idle_timeout())
    }

    pub(super) fn render(&mut self) {
        let Some(surface) = &mut self.surface else {
            return;
        };
        let now = Instant::now();
        let dt = now
            .duration_since(self.frames.last_frame)
            .as_secs_f32()
            .clamp(0.0, 0.1);
        self.frames.last_frame = now;
        let size = surface.logical_size();
        let mut input = self.input.take_frame((size.0 as f32, size.1 as f32), dt);
        let wallpaper_due = surface
            .panels
            .wallpaper_wakeup()
            .is_some_and(|d| d.as_millis() == 0);
        let force = self.frames.immediate || self.frames.animating || wallpaper_due;
        let mut trace = self.frames.begin_trace(now);
        match surface.render_if_needed(
            &self.graphics.device,
            &mut self.host,
            &self.i18n,
            &mut input,
            force,
            &mut trace,
            || {
                if self.frame_callback.is_none() {
                    self.frame_callback = Some(self.wl_surface.frame(&self.qh, ()));
                }
            },
        ) {
            Ok(outcome) => {
                self.images.request(&self.host);
                let portrait_change =
                    surface
                        .panels
                        .portrait(&mut self.host, &self.images, &self.i18n);
                let editing =
                    surface
                        .panels
                        .editor_step(&mut self.host, &self.images.wake, &self.i18n);
                let wallpaper_busy = surface.panels.wallpaper_step(
                    &self.graphics.device,
                    &mut self.host,
                    &self.images.wake,
                    &self.i18n,
                );
                self.frames
                    .finish(outcome.animating || portrait_change || editing || wallpaper_busy);
                trace.report(self.host.selected().as_str());
                let shape = match surface.device_cursor(&input) {
                    Some(true) => Shape::Grabbing,
                    Some(false) => Shape::Grab,
                    None => seat::cursor_shape(outcome.cursor),
                };
                self.set_cursor(shape);
                if let Some(fd) = self.ready_fd.take() {
                    signal_ready_fd(fd);
                }
            }
            Err(error) => self.fail(format!("render: {error}")),
        }
    }
}

impl Dispatch<WlCallback, ()> for App {
    fn event(
        app: &mut Self,
        callback: &WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if app.frame_callback.as_ref() == Some(callback) {
            app.frame_callback = None;
        }
    }
}

fn signal_ready_fd(fd: i32) {
    let byte: [u8; 1] = *b"1";
    // SAFETY: `fd` was passed by the caller as an open pipe/event descriptor
    // for the first-frame readiness handshake; writing one byte and closing it
    // completes the contract.
    unsafe {
        let _ = libc::write(fd, byte.as_ptr().cast(), byte.len());
        let _ = libc::close(fd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discrete_input_is_immediate_and_continuous_input_is_paced() {
        let mut schedule = Schedule::new();
        assert!(schedule.due(false, None));
        schedule.finish(false);
        assert!(!schedule.due(false, None));
        schedule.continuous_input();
        schedule.continuous_input();
        assert!(!schedule.due(true, None));
        assert!(schedule.due(false, None));
        schedule.discrete_input();
        schedule.continuous_input();
        assert!(schedule.due(true, None));
        schedule.finish(true);
        assert!(!schedule.due(true, None));
        assert!(schedule.due(false, None));
        schedule.finish(false);
        assert!(!schedule.due(false, Some(Duration::from_millis(50))));
        assert!(schedule.due(false, Some(Duration::ZERO)));
        assert!(!schedule.due(true, Some(Duration::ZERO)));
    }

    #[test]
    fn timing_covers_the_oldest_input_once() {
        let mut schedule = Schedule::new();
        schedule.tracing = true;
        schedule.continuous_input();
        let first = schedule.first_input.unwrap();
        schedule.discrete_input();
        assert_eq!(schedule.begin_trace(Instant::now()).input, Some(first));
        assert!(schedule.begin_trace(Instant::now()).input.is_none());
    }
}
