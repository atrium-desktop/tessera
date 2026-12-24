//! Browser and player behavior only. Session ownership, intervals, engine
//! accounting and JSON output are shared with the procedural producer.
use super::{common::driver::ManagedChild, *};
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    time::Instant,
};

struct Player {
    process: ManagedChild,
    log: PathBuf,
}
impl Player {
    fn start(cmd: &mut Command, log: PathBuf) -> Result<Self> {
        let file = fs::File::create(&log)?;
        let process = ManagedChild::spawn_group(
            cmd.stdin(Stdio::null())
                .stdout(file.try_clone()?)
                .stderr(file),
        )?;
        Ok(Self { process, log })
    }
    fn read(&mut self) -> Result<String> {
        if let Some(status) = self.process.try_wait()? {
            return Err(format!("player exited: {status}").into());
        }
        Ok(String::from_utf8_lossy(&fs::read(&self.log)?).into_owned())
    }
    fn wait(&mut self, ready: impl Fn(&str) -> bool) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(11);
        while Instant::now() < deadline {
            if ready(&self.read()?) {
                return Ok(());
            }
            sleep(Duration::from_millis(50));
        }
        Err("player did not reach requested playback state".into())
    }
}

fn mpv(session: &mut Session, clip: &Path, vo: &str, repetition: u32) -> Result<()> {
    let mut cmd = session.client("mpv");
    cmd.args([
        "--no-config",
        "--no-audio",
        "--hwdec=vaapi",
        "--loop-file=inf",
        "--msg-level=all=info",
    ])
    .arg(format!("--vo={vo}"));
    if vo == "gpu-next" {
        cmd.args(["--gpu-api=vulkan", "--gpu-context=waylandvk"]);
    }
    let mut player = Player::start(cmd.arg(clip), clip.with_extension("log"))?;
    player.wait(|log| log.contains("Using hardware decoding (vaapi)") && log.contains("VO: ["))?;
    session.wait_window(|w| w.app_id.as_deref() == Some("mpv"))?;
    let (sample, _, _) = observe::sample(session, 2, &[("player", player.process.id()?)], || {
        player.read()?;
        Ok(())
    })?;
    if sample.report.frames_submitted == 0 || sample.report.dmabuf_inputs.is_empty() {
        return Err("no active DMA-BUF playback".into());
    }
    sample.emit(
        session,
        Mode::Mpv,
        repetition,
        "playing",
        json!({"vo":vo,"decoder":"vaapi"}),
    );
    Ok(())
}

fn parent(pid: u32) -> Option<u32> {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()?
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

fn descendant(ancestor: u32, matches: impl Fn(&Path) -> bool) -> Result<u32> {
    for entry in fs::read_dir("/proc")?.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if !matches(&entry.path()) {
            continue;
        }
        let mut current = pid;
        while let Some(ppid) = parent(current) {
            if ppid == ancestor {
                return Ok(pid);
            }
            if ppid <= 1 {
                break;
            }
            current = ppid;
        }
    }
    Err("missing process in the test instance".into())
}

#[derive(Debug, serde::Deserialize)]
struct Playback {
    visible: bool,
    paused: bool,
    ms: u64,
    media_ms: u64,
    decoded: u64,
    total: u64,
    dropped: u64,
    viewport: Option<[u32; 2]>,
}

impl Playback {
    fn phase(&self) -> &'static str {
        if self.paused {
            if self.media_ms >= 8000 {
                "paused"
            } else {
                "waiting"
            }
        } else if self.media_ms < 4000 {
            "startup"
        } else {
            "steady"
        }
    }

    fn validate_progress(&self) -> Result<()> {
        if self.paused {
            if self.decoded != 0 || self.media_ms != 0 {
                return Err("video advanced while paused".into());
            }
        } else if self.decoded == 0 || self.media_ms == 0 {
            return Err("no video progress during playback".into());
        }
        Ok(())
    }

    fn validate(&self, submissions: u64) -> Result<()> {
        self.validate_progress()?;
        if !self.paused && self.visible && submissions == 0 {
            // Hidden playback can keep decoding with an idle desktop.
            return Err("visible playback had no desktop submissions".into());
        }
        Ok(())
    }

    fn delta(&self, start: &Self) -> Result<Self> {
        if self.visible != start.visible || self.paused != start.paused || self.ms <= start.ms {
            return Err("stale browser marker or playback state changed".into());
        }
        if self.viewport.is_none() || self.viewport != start.viewport {
            return Err("video box must fill a stable, scroll-free viewport".into());
        }
        let change = |a: u64, b: u64| a.checked_sub(b).ok_or("browser counter reset");
        Ok(Self {
            visible: self.visible,
            viewport: self.viewport,
            paused: self.paused,
            ms: self.ms - start.ms,
            media_ms: change(self.media_ms, start.media_ms)?,
            decoded: change(self.decoded, start.decoded)?,
            total: change(self.total, start.total)?,
            dropped: change(self.dropped, start.dropped)?,
        })
    }
}

fn marker(log: &str) -> Option<Playback> {
    let line = log.lines().rev().find(|line| line.contains("\"sample "))?;
    let fields = line.split_once("\"sample ")?.1.split_once('"')?.0;
    serde_json::from_str(fields).ok()
}

fn playback_ready(log: &str, phase: &str, visible: bool) -> bool {
    let Some(index) = log.rfind("\"sample ") else {
        return false;
    };
    let (prior, latest) = log.split_at(index);
    let (Some(start), Some(end)) = (marker(prior), marker(latest)) else {
        return false;
    };
    start.phase() == phase
        && end.phase() == phase
        && end.visible == visible
        && end
            .delta(&start)
            .and_then(|step| step.validate_progress())
            .is_ok()
}

// External players are opt-in. Never probe the host browser in synthetic modes.
fn browser_command(session: &Session, executable: Option<&Path>) -> Command {
    if let Some(path) = executable {
        return session.client(path);
    }
    let mut cmd = session.client("flatpak");
    cmd.args(["run", "--nosocket=x11", "com.google.Chrome"]);
    cmd
}

fn chrome(
    session: &mut Session,
    clip: &Path,
    fullscreen: bool,
    options: &Options,
    repetition: u32,
) -> Result<()> {
    let hide_video = options.hide_video;
    let page = clip.with_extension("html");
    fs::write(
        &page,
        r#"<!doctype html><title>Tessera playback probe</title><style>body{margin:0;background:black}
    video{display:block;width:100vw;height:100vh}</style><video autoplay muted loop src="clip.mp4"></video>
    <script>
    const v=document.querySelector("video");
    if(location.hash==='#hidden') v.style.visibility="hidden";
    setInterval(()=>{
        if (!v.paused && v.currentTime >= 8) v.pause();
        const q=v.getVideoPlaybackQuality();
        const visible=getComputedStyle(v).visibility==="visible";
        const root=document.documentElement, box=v.getBoundingClientRect();
        const fits=root.clientWidth===innerWidth && root.clientHeight===innerHeight &&
            root.scrollWidth===innerWidth && root.scrollHeight===innerHeight &&
            box.x===0 && box.y===0 && box.width===innerWidth && box.height===innerHeight;
        console.log("sample",JSON.stringify([visible,v.paused,Math.round(performance.now()),
            Math.round(v.currentTime*1000),v.webkitDecodedFrameCount,q.totalVideoFrames,q.droppedVideoFrames,
            fits ? [innerWidth,innerHeight] : null]));
    },100);
    </script>"#,
    )?;
    let profile = clip.with_extension(if fullscreen { "fullscreen" } else { "window" });
    fs::create_dir(&profile)?;
    let launch = || browser_command(session, options.browser.as_deref());
    let data_dir = format!("--user-data-dir={}", profile.display());
    let version = ManagedChild::output(
        launch().args([&data_dir, "--version"]).stderr(Stdio::null()),
        Duration::from_secs(8),
    )
    .map_err(|e| {
        format!(
            "cannot query optional browser version ({e}). Use chrome --browser PATH or run test without a browser"
        )
    })?;
    let version = std::str::from_utf8(&version)?.trim();
    if version.is_empty() {
        return Err("browser --version returned no version".into());
    }
    let mut cmd = launch();
    cmd.arg(data_dir).args([
        "--no-first-run",
        "--disable-background-networking",
        "--ozone-platform=wayland",
        "--enable-logging=stderr",
        "--vmodule=*video_decoder*=2",
    ]);
    if fullscreen {
        cmd.arg("--kiosk");
    }
    let fragment = if hide_video { "#hidden" } else { "" };
    let mut browser = Player::start(
        cmd.arg(format!("file://{}{fragment}", page.display())),
        profile.join("browser.log"),
    )?;
    browser.wait(|log| playback_ready(log, "startup", !hide_video))?;
    let window = session.wait_window(|w| {
        w.state.fullscreen == fullscreen
            && w.title
                .as_deref()
                .is_some_and(|title| title.contains("Tessera playback probe"))
    })?;
    let shell = descendant(session.frame()?.compositor_pid, |p| {
        fs::read_to_string(p.join("comm")).is_ok_and(|s| s.trim() == "tessera-shell")
    })?;
    let gpu = descendant(browser.process.id()?, |p| {
        fs::read(p.join("cmdline"))
            .is_ok_and(|s| String::from_utf8_lossy(&s).contains("--type=gpu-process"))
    })?;
    for phase in ["startup", "steady", "paused"] {
        if phase != "startup" {
            browser.wait(|log| playback_ready(log, phase, !hide_video))?;
        }
        let (sample, first, last) =
            observe::sample(session, 2, &[("chrome_gpu", gpu), ("shell", shell)], || {
                let point = marker(&browser.read()?).ok_or("missing video marker")?;
                if point.phase() != phase || point.visible == hide_video {
                    return Err("video state changed during measurement".into());
                }
                Ok(point)
            })?;
        let progress = last.delta(&first)?;
        progress.validate(sample.report.frames_submitted)?;
        let details = json!({
            "fullscreen": fullscreen,
            "video_visible": progress.visible,
            "browser_version": version,
            "browser_app_id": window.app_id,
            "browser_launcher": if options.browser.is_some() { "executable" } else { "flatpak" },
            "viewport_css_px": progress.viewport,
            "media_start_ms": first.media_ms,
            "media_end_ms": last.media_ms,
            "dropped_before": first.dropped,
            "total_before": first.total,
            "decoded_frames": progress.decoded,
            "browser_sample_ms": progress.ms,
            "total_video_frames": progress.total,
            "dropped_video_frames": progress.dropped,
            "window_size": window.size,
            "vaapi_initialized": browser.read()?.contains("VaapiVideoDecoder()"),
        });
        sample.emit(session, Mode::Chrome, repetition, phase, details);
    }
    Ok(())
}

pub fn run(
    options: &Options,
    power: Option<&super::acceptance::Power>,
    repetition: u32,
) -> Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("tessera-video-")
        .tempdir()?;
    let clip = dir.path().join("clip.mp4");
    ManagedChild::output(
        Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                // Attach all three tags to input frames. Encoder options alone
                // can leave the H.264 primaries and transfer unspecified.
                "testsrc2=size=640x360:rate=30,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709",
                "-an",
                "-t",
                "14",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
            ])
            .arg(&clip),
        Duration::from_secs(20),
    )?;
    for second in [false, true] {
        Session::run(&options.desktop, power, |session| {
            if options.mode == Mode::Chrome {
                chrome(session, &clip, second, options, repetition)
            } else {
                let vo = if second { "gpu-next" } else { "dmabuf-wayland" };
                mpv(session, &clip, vo, repetition)
            }
        })?;
    }
    Ok(())
}

#[test]
fn browser_quality_has_independent_endpoints() -> Result<()> {
    let log = r#"INFO "sample [true,false,100,100,13,12,1,[1280,720]]", source: probe"#;
    let first = marker(log).ok_or("missing initial marker")?;
    assert!(first.delta(&first).is_err());
    let last = marker(&format!(
        r#"{log}
INFO "sample [true,false,1100,1100,43,42,3,[1280,720]]", source: probe"#
    ))
    .ok_or("missing final marker")?;
    let delta = last.delta(&first)?;
    assert_eq!(
        (delta.ms, delta.decoded, delta.total, delta.dropped),
        (1000, 30, 30, 2)
    );
    assert!(
        Playback {
            visible: false,
            ..last
        }
        .delta(&first)
        .is_err()
    );
    assert!(Playback { dropped: 0, ..last }.delta(&first).is_err());
    assert!(
        Playback {
            paused: true,
            ..last
        }
        .delta(&first)
        .is_err()
    );
    assert!(delta.validate(0).is_err());
    assert!(delta.validate(1).is_ok());
    let hidden = Playback {
        visible: false,
        ..delta
    };
    assert!(hidden.validate(0).is_ok());
    assert!(
        Playback {
            decoded: 0,
            ..hidden
        }
        .validate(0)
        .is_err()
    );
    assert!(marker(&format!("{log}\n\"sample [false,")).is_none());
    Ok(())
}

#[test]
fn browser_measurement_rejects_overflow_and_resize() -> Result<()> {
    let first =
        marker(r#""sample [true,false,100,100,3,3,0,[1280,720]]""#).ok_or("initial sample")?;
    let overflow =
        marker(r#""sample [true,false,200,200,6,6,0,null]""#).ok_or("overflow sample")?;
    let resized =
        marker(r#""sample [true,false,300,300,9,9,0,[1265,705]]""#).ok_or("resized sample")?;
    assert!(overflow.delta(&first).is_err());
    assert!(resized.delta(&overflow).is_err());
    assert!(resized.delta(&first).is_err());
    Ok(())
}

#[test]
fn playback_readiness_requires_two_matching_markers() {
    let playing = r#""sample [true,false,100,100,3,3,0,[1280,720]]"
"sample [true,false,200,200,6,6,0,[1280,720]]""#;
    assert!(playback_ready(playing, "startup", true));
    assert!(!playback_ready(playing, "startup", false));
    let paused = format!(
        r#"{playing}
"sample [true,true,8300,8000,6,6,0,[1280,720]]""#
    );
    assert!(!playback_ready(&paused, "paused", true));
    assert!(playback_ready(
        &format!(
            r#"{paused}
"sample [true,true,8400,8000,6,6,0,[1280,720]]""#
        ),
        "paused",
        true
    ));
}

#[test]
fn chrome_phases_follow_media_time_and_reject_stalled_clocks() {
    let crossing = r#""sample [true,false,5300,3900,118,118,2,[1280,720]]"
"sample [true,false,5400,4000,121,121,2,[1280,720]]""#;
    assert!(!playback_ready(crossing, "startup", true));
    assert!(!playback_ready(crossing, "steady", true));
    let next = |time| {
        format!(
            r#"{crossing}
"sample [true,false,5500,{time},124,124,3,[1280,720]]""#
        )
    };
    assert!(!playback_ready(&next(4000), "steady", true));
    assert!(!playback_ready(&next(3999), "steady", true));
    assert!(playback_ready(&next(4100), "steady", true));
    let initial = r#""sample [true,true,10,0,0,0,0,[1280,720]]"
"sample [true,true,110,0,0,0,0,[1280,720]]""#;
    assert!(!playback_ready(initial, "paused", true));
}
