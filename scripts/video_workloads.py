"""Independent workloads for the same six composition phases."""

from pathlib import Path
import shutil
import socket
import subprocess
import sys
import time


FIXTURE = Path(__file__).resolve().parents[1] / "target/release-fast/tessera-window-pace"


class PatternScene:
    """Two opaque Wayland clients. No video decoder or player GPU counters."""

    roots = ()
    title = "Tessera Pattern"
    cover_id = "org.tessera.Cover"
    warmup = 0
    phases = ("fullscreen", "covered", "idle", "marker", "fill", "exposed")

    def __init__(self, launch, stack, work, width, height, digest):
        self.launch, self.stack, self.work = launch, stack, work
        self.metadata = dict(workload="shm", fixture_sha256=digest(FIXTURE))
        self.background = self.client("Pattern", width, height)
        self.command(self.background, b"F")
        self.cover = None

    def client(self, role, width, height):
        path = self.work / role
        with socket.socket(socket.AF_UNIX) as listener:
            listener.bind(str(path))
            listener.listen(1)
            listener.settimeout(5)
            self.launch(role, [FIXTURE, "--scene", role, str(width), str(height), path])
            stream = self.stack.enter_context(listener.accept()[0])
            stream.settimeout(4)
            return stream

    @staticmethod
    def command(stream, command):
        stream.sendall(command)
        value = stream.recv(8, socket.MSG_WAITALL)
        if len(value) != 8:
            raise RuntimeError("incomplete scene acknowledgement")
        return int.from_bytes(value, "big")

    def add_cover(self, width, height):
        self.cover = self.client("Cover", width, height)
        self.command(self.cover, b"F")

    def begin(self, name, windows, video):
        self.producer = self.cover if name in ("marker", "fill") else self.background
        command = {"idle": b"i", "marker": b"c"}.get(name, b"f")
        self.start = self.command(self.producer, command)
        return self.title

    def end(self, name):
        commits = self.command(self.producer, b"i") - self.start
        if (commits == 0) != (name == "idle"):
            raise RuntimeError(f"unexpected client activity in {name}")
        return {"producer_commits_including_settle": commits}

    def finish(self):
        self.cover.sendall(b"q")
        self.background.sendall(b"q")


# A file URL and an offline browser keep playback independent of the network.
# Change the title only at phase boundaries so a heartbeat cannot cause damage.
PAGE = """<!DOCTYPE html><title>starting</title>
<style>body{margin:0;background:black}video{width:100vw;height:100vh;display:block}</style>
<video autoplay muted loop playsinline src="clip.mp4"></video>
<script>
const video = document.querySelector("video");
video.addEventListener("playing", () => {
  document.title = "playing";
  setTimeout(() => {
    video.pause();
    document.title = "paused";
    setTimeout(async () => {
      await video.play();
      document.title = "resumed";
    }, 23000);
  }, %d);
}, {once:true});
</script>
"""

# Keep the same foreground surface and grid throughout the three paused controls.
TERMINAL = """
import pathlib, sys, time
mode = pathlib.Path(sys.argv[1])
for n in range(60 * 90):
    state = mode.read_text()
    if state == "counter":
        print(f"\\r{n:08d}", end="", flush=True)
    elif state == "scroll":
        print(f"{n:08d} " + "abcdefghij" * 8, flush=True)
    time.sleep(1 / 60)
"""


def wait_for(check, seconds=12):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if value := check():
            return value
        time.sleep(0.15)
    raise TimeoutError("test session did not reach the expected state")


class BrowserScene:
    title = "playing"
    cover_id = "foot"
    phases = ("fullscreen", "covered", "idle", "counter", "scroll", "exposed")

    def __init__(self, launch, work, clip, backend, digest):
        self.launch = launch
        site = work / "site"
        site.mkdir()
        shutil.copyfile(clip, site / "clip.mp4")
        self.warmup = 6 if backend == "drm" else 0
        (site / "index.html").write_text(PAGE % ((20 + self.warmup) * 1000))
        self.mode = work / "mode"
        self.mode.write_text("idle")
        chrome = ["flatpak", "run", f"--filesystem={site}", "--nosocket=x11", "--socket=wayland",
                  "--unshare=network", "com.google.Chrome", f"--user-data-dir={site}/profile",
                  "--no-first-run", "--no-default-browser-check", "--disable-background-networking",
                  "--disable-sync", "--ozone-platform=wayland", "--app=" + (site / "index.html").as_uri()]
        build = subprocess.check_output(
            ["flatpak", "info", "--show-commit", "com.google.Chrome"], text=True).strip()
        self.metadata = dict(workload="chrome", clip_sha256=digest(site / "clip.mp4"),
                             chrome=chrome, chrome_build=build)
        self.player = launch("chrome", chrome)
        self.roots = [self.player.pid]

    def add_cover(self, width, height):
        self.launch("foot", ["foot", "--config=/dev/null", sys.executable, "-c", TERMINAL, self.mode])

    def begin(self, name, windows, video):
        title = "playing" if name in ("fullscreen", "covered") else "resumed" if name == "exposed" else "paused"
        if name in ("idle", "exposed"):
            wait_for(lambda: any(w["id"] == video and w["title"] == title for w in windows()))
        if name in ("counter", "scroll"):
            self.mode.write_text(name)
        return title

    def end(self, name):
        if name == "scroll":
            self.mode.write_text("idle")
        return {}

    def finish(self):
        # Let Chrome complete profile writes before cleaning up its private directory.
        try:
            self.player.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass  # The process-group cleanup in the runner handles a hung player.
