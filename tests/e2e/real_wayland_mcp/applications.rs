//! Opt-in toolkit and browser qualification on the private test compositor.
use super::*;

struct Probe(Child);

// Stop the private display on unwind as well as on the success path. An
// IPC connection may otherwise keep its operation sender alive indefinitely.
struct StopDisplay(mpsc::Sender<CompositorOp>);

impl Drop for StopDisplay {
    fn drop(&mut self) {
        let _ = self.0.send(CompositorOp::Shutdown);
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "needs Qt6 Widgets development files and a C++ compiler"]
fn qt_editor_saves_typed_text() {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("editor");
    let flags = Command::new("pkg-config")
        .args(["--cflags", "--libs", "Qt6Widgets"])
        .output()
        .unwrap();
    assert!(flags.status.success());
    assert!(
        Command::new("c++")
            .args(["-std=c++17", "-fPIC", "-o"])
            .arg(&binary)
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/fixtures/mcp_editor.cpp"
            ))
            .args(
                std::str::from_utf8(&flags.stdout)
                    .unwrap()
                    .split_whitespace()
            )
            .status()
            .unwrap()
            .success()
    );
    let document = dir.path().join("document.txt");
    let mut app = Command::new(binary);
    app.env("QT_QPA_PLATFORM", "wayland")
        .env("HOME", dir.path())
        .arg(&document);
    exercise(app, "Tessera qualification editor", "Document saved", true);
    assert_eq!(std::fs::read(&document).unwrap(), b"test");
}

#[test]
#[ignore = "needs Flatpak Chrome and an isolated session bus"]
fn chrome_activates_local_page_button() {
    let mut app = Command::new("flatpak");
    // Ignore installed filesystem overrides (including explicit /tmp and
    // document mounts). Give every run its own profile in the sandbox.
    let nonce = tempfile::tempdir().unwrap();
    let profile = format!(
        "--user-data-dir=/tmp/{}",
        nonce.path().file_name().unwrap().to_str().unwrap()
    );
    app.args([
        "run",
        "--sandbox",
        "--nofilesystem=host:reset",
        "--session-bus",
        "--talk-name=org.freedesktop.portal.Flatpak",
        "--unshare=network",
        "--nosocket=x11",
        "--nosocket=fallback-x11",
        "--socket=wayland",
        "com.google.Chrome",
        "--ozone-platform=wayland",
        "--disable-gpu",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-sync",
        &profile,
        "--window-size=900,640",
        "data:text/html,<title>Qualification ready</title><button style='background:rgb(0,220,30);border:0;padding:40px;margin:120px' onclick=\"document.title='Qualification passed';this.disabled=true\">Confirm test</button>",
    ]);
    exercise(app, "Qualification ready", "Qualification passed", false);
}

fn exercise(mut app: Command, ready: &str, done: &str, type_text: bool) {
    let dir = tempfile::tempdir().unwrap();
    let runtime = dir.path().to_path_buf();
    let (socket, tx, thread) = spawn_real_wayland_compositor(runtime.clone());
    let stop = StopDisplay(tx.clone());
    let ipc = runtime.join("tessera.sock");
    let handler = Arc::new(RealWaylandIpcHandler {
        tx: tx.clone(),
        paired: Mutex::new(None),
    });
    let _server = IpcServer::start(&ipc, Arc::clone(&handler)).unwrap();
    let mut child = Probe(
        app.env_remove("DISPLAY")
            .env("WAYLAND_DISPLAY", socket.file_name().unwrap())
            .env("XDG_SESSION_TYPE", "wayland")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(25);
    let window = loop {
        if let Some(win) = handler
            .windows()
            .iter()
            .find(|w| w.title.as_deref().is_some_and(|s| s.contains(ready)))
        {
            break win.id;
        }
        assert_eq!(
            child.0.try_wait().unwrap(),
            None,
            "application exited before mapping"
        );
        assert!(
            Instant::now() < deadline,
            "application did not map the expected test window"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    let mut client = McpAiClient::spawn(&ipc, &runtime, &runtime.join("data"), "qualification");
    let _ = tool_json(&client.call_tool("interaction_domain_ensure", json!({})));
    // Toolkit startup can transiently change the authority revision. Require two
    // identical singleton previews before committing the disposable handoff.
    let mut previous = Value::Null;
    let preview = loop {
        let preview = tool_json(&client.call_tool(
            "interaction_domain_preview_transfer",
            json!({"window_id":window.0}),
        ));
        assert_eq!(preview["transfer"]["expected_members"], json!([window.0]));
        if preview == previous {
            break preview;
        }
        previous = preview;
        assert!(Instant::now() < deadline, "preview did not stabilize");
        std::thread::sleep(Duration::from_millis(200));
    };
    let transfer = tool_json(&client.call_tool(
        "interaction_domain_transfer_window",
        preview["transfer"].clone(),
    ));
    assert_eq!(transfer["status"], "committed", "{}", transfer["message"]);
    if type_text {
        // Tab leaves the editor after typing. A blinking caret repaints the same
        // surface during model inference and correctly invalidates an older click.
        std::thread::sleep(Duration::from_millis(200));
        let obs = tool_json(&client.call_tool("interaction_domain_observe", json!({})));
        let result = tool_json(&client.call_tool(
            "interaction_domain_act",
            json!({
                "target_window_id":window.0,"observation_token":obs["observation_token"],
                "coordinate_space":"window_local","actions":[
                    {"type":"key_press","code":20},{"type":"key_press","code":18},
                    {"type":"key_press","code":31},{"type":"key_press","code":20},{"type":"key_press","code":15}]
            }),
        ));
        assert_eq!(
            result["disposition"], "dispatched",
            "refusal: {}",
            result["refusal"]["reason"]
        );
    }
    let picker = std::env::var_os("TESSERA_MCP_VISION_PICKER");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut previous = None;
    let mut stable_since = Instant::now();
    let (observation, response) = loop {
        assert!(
            Instant::now() < deadline,
            "the directed scene never stabilized"
        );
        // Stall the reader after the first bytes. A full-size PNG cannot
        // fit in the pipe and the trace must attribute this delay to writing.
        client.send_request(
            "tools/call",
            json!({"name":"interaction_domain_capture","arguments":{}}),
        );
        assert!(!client.stdout.fill_buf().unwrap().is_empty());
        std::thread::sleep(Duration::from_millis(300));
        let response = client.receive_response();
        let obs = tool_json(&response);
        let windows = obs["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 1);
        let target = &windows[0];
        assert_eq!(target["id"], window.0);
        assert_eq!(target["enabled"], true);
        assert_eq!(target["read_only"], false);
        assert!(target["title"].as_str().unwrap().contains(ready));
        let state = (
            obs["revision"].as_u64().unwrap(),
            target["revision"].as_u64().unwrap(),
        );
        // Chrome can repaint its startup UI several frames after the page
        // title appears. Count quiet time only while both revisions agree.
        if previous.replace(state) != Some(state) {
            stable_since = Instant::now();
        } else if type_text || stable_since.elapsed() >= Duration::from_secs(5) {
            break (obs, response);
        }
    };
    let (x, y) = if let Some(picker) = &picker {
        // Use precisely the inline raster the host received. The independent
        // picker has no dependency on the deterministic colour locator.
        let image = response["result"]["content"]
            .as_array()
            .unwrap()
            .iter()
            .find(|part| part["type"] == "image")
            .unwrap();
        assert_eq!(image["mimeType"], "image/png");
        let png = decode_base64(image["data"].as_str().unwrap());
        assert_eq!(observation["image_bytes"], png.len());
        let path = observation["image_path"].as_str().unwrap();
        assert!(
            std::fs::read(path).unwrap() == png,
            "inline and stored captures differ"
        );
        let output = Command::new("timeout")
            .args(["--kill-after=1s", "--", "12s"])
            .arg(picker)
            .arg(path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(output.status.success(), "image picker failed or timed out");
        serde_json::from_slice::<(i32, i32)>(&output.stdout).expect("expected [x,y] from picker")
    } else {
        ai_vision_find_green_save_button(&response)
    };
    assert!((0..observation["width"].as_i64().unwrap()).contains(&i64::from(x)));
    assert!((0..observation["height"].as_i64().unwrap()).contains(&i64::from(y)));
    let result = tool_json(&client.call_tool(
        "interaction_domain_act",
        json!({
            "target_window_id": window.0,
            "observation_token": observation["observation_token"],
            "coordinate_space": "capture_pixel",
            "actions": [{"type":"click","x":x,"y":y,"button":"left"}]
        }),
    ));
    assert_eq!(
        result["disposition"], "dispatched",
        "refusal: {}",
        result["refusal"]["reason"]
    );
    assert_eq!(result["application_confirmed"], false);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let obs = tool_json(&client.call_tool("interaction_domain_observe", json!({})));
        if obs["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["id"] == window.0 && w["title"].as_str().is_some_and(|s| s.contains(done)))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "client never confirmed the effect"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    let calls = client.next_id - 1;
    client.finish();
    let trace = std::fs::read_to_string(runtime.join("bridge.jsonl")).unwrap();
    // Exercise the actual qualification reader and managed-domain recovery
    // over separate process lifetimes while this application is still mapped.
    let status = Command::new("python3")
        .arg("-B")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../scripts/qualify-computer-use.py"
        ))
        .args(["probe", "--bridge"])
        .arg(crate::common::binary("tessera-mcp"))
        .env("TESSERA_MCP_SOCKET", &ipc)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("TESSERA_MCP_LABEL", "Real Wayland E2E AI")
        .env("TESSERA_MCP_DATA_DIR", runtime.join("data"))
        .env("TESSERA_MCP_INSTANCE_ID", "qualification")
        .status()
        .unwrap();
    assert!(status.success(), "recovery and pressure probe failed");
    let mut recovered = McpAiClient::spawn(&ipc, &runtime, &runtime.join("data"), "qualification");
    let reset = tool_json(&recovered.call_tool("interaction_domain_reset", json!({})));
    assert_eq!(reset["status"], "revoked");
    recovered.finish();
    // The reset must restore the human seat before it can request a normal
    // toplevel close. Keep the compositor alive until the client exits.
    tx.send(CompositorOp::Close(window)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(status.success(), "application exited abnormally: {status}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "application did not close after reset"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    drop(child);
    let events: Vec<Value> = trace
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event["format"], "tessera-mcp-v1");
        assert_eq!(event["seq"], index + 1);
        assert_eq!(event["written"], true);
        if event["tool"] == "interaction_domain_act" {
            assert_eq!(event["outcome"], "dispatched");
        } else {
            assert_eq!(event["outcome"], "ok");
        }
        if event["tool"] == "interaction_domain_capture" {
            assert_eq!(event["attached"], true);
            assert!(event["write_us"].as_u64().unwrap() >= 250_000);
        }
    }
    let clicks: Vec<_> = events
        .iter()
        .filter(|e| e["tool"] == "interaction_domain_act" && e["outcome"] == "dispatched")
        .collect();
    assert_eq!(clicks.len(), if type_text { 2 } else { 1 });
    let capture = events
        .iter()
        .rfind(|e| e["tool"] == "interaction_domain_capture")
        .unwrap();
    assert_eq!(events.len() as u64, calls, "missing bridge timing records");
    eprintln!(
        "qualification capture_us={} write_us={} dispatch_us={} picker={}",
        capture["call_us"],
        capture["write_us"],
        clicks.last().unwrap()["call_us"],
        if picker.is_some() {
            "external"
        } else {
            "color"
        }
    );
    drop(stop);
    thread.join().unwrap();
}
