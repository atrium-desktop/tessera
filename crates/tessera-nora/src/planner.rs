//! Pluggable intent planning providers for Nora (ADR-0341).
//!
//! - [`LocalIntentProvider`]: deterministic, zero-network planner for common
//!   English and Chinese desktop intents.
//! - [`OpenAiCompatibleProvider`]: standards-based HTTP/1.1 tool-calling
//!   provider compatible with local Ollama, llama.cpp, vLLM, and OpenAI-style
//!   gateways, projecting directly from `EntryDescriptor` JSON Schemas.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde_json::{Value, json};
use tessera_protocol::{DesktopContextSnapshot, EntryDescriptor};

/// One planned desktop entry invocation.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlannedStep {
    pub entry_id: String,
    #[serde(default = "default_empty_obj")]
    pub params: Value,
    #[serde(default)]
    pub rationale: String,
}

fn default_empty_obj() -> Value {
    json!({})
}

/// Output of a [`NoraProvider`] planning turn.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum PlanOutcome {
    /// Direct informational reply with no desktop mutations needed.
    Reply(String),
    /// A short human-facing reply plus ordered desktop entry calls to execute.
    Steps {
        reply: String,
        steps: Vec<PlannedStep>,
    },
}

/// Model-neutral planning seam for Nora.
pub trait NoraProvider {
    fn name(&self) -> &str;

    fn plan(
        &self,
        prompt: &str,
        context: &DesktopContextSnapshot,
        entries: &[EntryDescriptor],
    ) -> Result<PlanOutcome, String>;
}

/// Deterministic, zero-latency local intent planner supporting English and
/// Chinese desktop commands and context queries.
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalIntentProvider;

impl NoraProvider for LocalIntentProvider {
    fn name(&self) -> &str {
        "local-intent"
    }

    fn plan(
        &self,
        prompt: &str,
        context: &DesktopContextSnapshot,
        _entries: &[EntryDescriptor],
    ) -> Result<PlanOutcome, String> {
        let trimmed = prompt.trim();
        let lower = trimmed.to_ascii_lowercase();

        // 1. Status / context inspection
        if contains_any(
            &lower,
            trimmed,
            &[
                "status",
                "context",
                "overview",
                "what's open",
                "what is open",
            ],
            &["状态", "桌面情况", "有什么窗口", "打开了什么", "概览信息"],
        ) {
            return Ok(PlanOutcome::Reply(summarize_context(context)));
        }

        // 2. Session lifecycle (Sensitive — always gated by Steward confirmation)
        if contains_any(
            &lower,
            trimmed,
            &["power off", "shutdown", "shut down"],
            &["关机"],
        ) {
            return Ok(steps(
                "Preparing to power off the machine.",
                vec![step("session.power_off", json!({}), "Power off host")],
            ));
        }
        if contains_any(&lower, trimmed, &["reboot", "restart"], &["重启"]) {
            return Ok(steps(
                "Preparing to reboot the machine.",
                vec![step("session.reboot", json!({}), "Reboot host")],
            ));
        }
        if contains_any(
            &lower,
            trimmed,
            &["suspend", "sleep"],
            &["休眠", "挂起", "睡眠"],
        ) {
            return Ok(steps(
                "Preparing to suspend the machine.",
                vec![step("session.suspend", json!({}), "Suspend host")],
            ));
        }

        // 3. Microphone mute (Sensitive)
        if contains_any(
            &lower,
            trimmed,
            &["mute mic", "unmute mic", "microphone mute", "toggle mic"],
            &["静音麦克风", "关麦克风", "开麦克风", "麦克风静音"],
        ) {
            return Ok(steps(
                "Toggling microphone mute.",
                vec![step(
                    "audio.toggle_mic_mute",
                    json!({}),
                    "Toggle default microphone mute",
                )],
            ));
        }

        // 4. Audio volume & mute
        if contains_any(
            &lower,
            trimmed,
            &["mute", "unmute", "toggle mute", "silence"],
            &["静音", "取消静音"],
        ) {
            return Ok(steps(
                "Toggling output audio mute.",
                vec![step("audio.toggle_mute", json!({}), "Toggle output mute")],
            ));
        }
        if contains_any(&lower, trimmed, &["volume"], &["音量", "声音"]) {
            if let Some(level) = extract_percentage(trimmed) {
                return Ok(steps(
                    &format!("Setting output volume to {level}%."),
                    vec![step(
                        "audio.set_volume",
                        json!({ "level": level }),
                        "Set output volume",
                    )],
                ));
            }
            if contains_any(
                &lower,
                trimmed,
                &["up", "louder", "increase"],
                &["大一点", "调高", "加"],
            ) {
                return Ok(steps(
                    "Increasing volume by 10%.",
                    vec![step(
                        "audio.step_volume",
                        json!({ "delta": 10 }),
                        "Increase output volume",
                    )],
                ));
            }
            if contains_any(
                &lower,
                trimmed,
                &["down", "quieter", "decrease", "lower"],
                &["小一点", "调低", "减"],
            ) {
                return Ok(steps(
                    "Decreasing volume by 10%.",
                    vec![step(
                        "audio.step_volume",
                        json!({ "delta": -10 }),
                        "Decrease output volume",
                    )],
                ));
            }
        }

        // 5. Brightness
        if contains_any(&lower, trimmed, &["brightness"], &["亮度"])
            && let Some(level) = extract_percentage(trimmed)
        {
            return Ok(steps(
                &format!("Setting screen brightness to {level}%."),
                vec![step(
                    "display.set_brightness",
                    json!({ "level": level }),
                    "Set display brightness",
                )],
            ));
        }

        // 6. Do Not Disturb
        if contains_any(
            &lower,
            trimmed,
            &["do not disturb", "dnd"],
            &["勿扰", "免打扰"],
        ) {
            let enabled = !contains_any(&lower, trimmed, &["off", "disable"], &["关闭", "取消"]);
            return Ok(steps(
                if enabled {
                    "Enabling Do Not Disturb."
                } else {
                    "Disabling Do Not Disturb."
                },
                vec![step(
                    "dnd.set",
                    json!({ "enabled": enabled }),
                    "Set Do Not Disturb",
                )],
            ));
        }

        // 7. Wi-Fi & Bluetooth
        if contains_any(&lower, trimmed, &["wifi", "wi-fi"], &["无线网", "wifi"]) {
            if contains_any(&lower, trimmed, &["scan"], &["扫描", "搜索"]) {
                return Ok(steps(
                    "Scanning for Wi-Fi networks.",
                    vec![step("network.scan_wifi", json!({}), "Scan Wi-Fi")],
                ));
            }
            let enabled = !contains_any(&lower, trimmed, &["off", "disable"], &["关闭", "关掉"]);
            return Ok(steps(
                if enabled {
                    "Enabling Wi-Fi."
                } else {
                    "Disabling Wi-Fi."
                },
                vec![step(
                    "network.set_wifi",
                    json!({ "enabled": enabled }),
                    "Toggle Wi-Fi",
                )],
            ));
        }
        if contains_any(&lower, trimmed, &["bluetooth"], &["蓝牙"]) {
            if contains_any(&lower, trimmed, &["scan"], &["扫描", "搜索"]) {
                return Ok(steps(
                    "Scanning for Bluetooth devices.",
                    vec![step("bluetooth.scan", json!({}), "Scan Bluetooth")],
                ));
            }
            let enabled = !contains_any(&lower, trimmed, &["off", "disable"], &["关闭", "关掉"]);
            return Ok(steps(
                if enabled {
                    "Enabling Bluetooth."
                } else {
                    "Disabling Bluetooth."
                },
                vec![step(
                    "bluetooth.set_enabled",
                    json!({ "enabled": enabled }),
                    "Toggle Bluetooth",
                )],
            ));
        }

        // 8. Workspaces & Vista
        if contains_any(&lower, trimmed, &["vista", "overview"], &["概览", "总览"]) {
            return Ok(steps(
                "Toggling Vista overview.",
                vec![step("vista.toggle", json!({}), "Toggle Vista")],
            ));
        }
        if contains_any(
            &lower,
            trimmed,
            &["next workspace"],
            &["下一个工作区", "右工作区"],
        ) {
            return Ok(steps(
                "Switching to the next workspace.",
                vec![step(
                    "workspace.switch_relative",
                    json!({ "direction": "next" }),
                    "Switch to next workspace",
                )],
            ));
        }
        if contains_any(
            &lower,
            trimmed,
            &["previous workspace", "prev workspace"],
            &["上一个工作区", "左工作区"],
        ) {
            return Ok(steps(
                "Switching to the previous workspace.",
                vec![step(
                    "workspace.switch_relative",
                    json!({ "direction": "prev" }),
                    "Switch to previous workspace",
                )],
            ));
        }

        // 9. Focused window actions
        if contains_any(
            &lower,
            trimmed,
            &["close window", "close current"],
            &["关闭窗口", "关闭当前窗口"],
        ) && let Some(id) = context.focused_window_id
        {
            return Ok(steps(
                &format!("Closing focused window #{}.", id.0),
                vec![step(
                    "window.close",
                    json!({ "id": id.0 }),
                    "Close focused window",
                )],
            ));
        }
        if contains_any(&lower, trimmed, &["maximize"], &["最大化"])
            && let Some(id) = context.focused_window_id
        {
            return Ok(steps(
                &format!("Maximizing focused window #{}.", id.0),
                vec![step(
                    "window.set_maximized",
                    json!({ "id": id.0, "maximized": true }),
                    "Maximize focused window",
                )],
            ));
        }
        if contains_any(&lower, trimmed, &["minimize"], &["最小化"])
            && let Some(id) = context.focused_window_id
        {
            return Ok(steps(
                &format!("Minimizing focused window #{}.", id.0),
                vec![step(
                    "window.minimize",
                    json!({ "id": id.0 }),
                    "Minimize focused window",
                )],
            ));
        }

        Ok(PlanOutcome::Reply(format!(
            "I didn't match '{trimmed}' to a local deterministic intent. Configure TESSERA_NORA_ENDPOINT + TESSERA_NORA_MODEL for full LLM planning, or run `tessera entry list` to inspect available desktop entries."
        )))
    }
}

/// Configuration for an OpenAI-compatible HTTP/1.1 tool-calling endpoint
/// (e.g. local Ollama `http://127.0.0.1:11434/v1/chat/completions`).
#[derive(Debug, Clone)]
pub struct OpenAiCompatibleConfig {
    pub host_port: String,
    pub path: String,
    pub model: String,
    pub api_key: Option<String>,
    pub timeout: Duration,
}

impl OpenAiCompatibleConfig {
    /// Load configuration from `TESSERA_NORA_ENDPOINT`, `TESSERA_NORA_MODEL`,
    /// and optional `TESSERA_NORA_API_KEY`.
    pub fn from_env() -> Option<Self> {
        let endpoint = std::env::var("TESSERA_NORA_ENDPOINT").ok()?;
        let model = std::env::var("TESSERA_NORA_MODEL").ok()?;
        let api_key = std::env::var("TESSERA_NORA_API_KEY").ok();
        let Some(stripped) = endpoint.strip_prefix("http://") else {
            log::warn!(
                "TESSERA_NORA_ENDPOINT='{endpoint}' must use an http:// URL (e.g. http://127.0.0.1:11434/v1/chat/completions); falling back to local-intent planner"
            );
            return None;
        };
        let (host_port, path) = match stripped.find('/') {
            Some(idx) => (&stripped[..idx], &stripped[idx..]),
            None => (stripped, "/v1/chat/completions"),
        };
        Some(Self {
            host_port: host_port.to_string(),
            path: path.to_string(),
            model,
            api_key,
            timeout: Duration::from_secs(30),
        })
    }
}

/// OpenAI-compatible HTTP/1.1 tool-calling planner built on `std::net::TcpStream`
/// with zero additional external dependencies.
#[derive(Debug, Clone)]
pub struct OpenAiCompatibleProvider {
    config: OpenAiCompatibleConfig,
}

impl OpenAiCompatibleProvider {
    pub fn new(config: OpenAiCompatibleConfig) -> Self {
        Self { config }
    }

    /// Project canonical `EntryDescriptor`s directly into OpenAI tool schemas.
    pub fn project_tools(entries: &[EntryDescriptor]) -> Vec<Value> {
        entries
            .iter()
            .map(|entry| {
                json!({
                    "type": "function",
                    "function": {
                        "name": entry.id.replace('.', "__"),
                        "description": format!("[{:?}/{:?}] {}", entry.kind, entry.risk, entry.summary),
                        "parameters": entry.input_schema,
                    }
                })
            })
            .collect()
    }
}

impl NoraProvider for OpenAiCompatibleProvider {
    fn name(&self) -> &str {
        "openai-compatible"
    }

    fn plan(
        &self,
        prompt: &str,
        context: &DesktopContextSnapshot,
        entries: &[EntryDescriptor],
    ) -> Result<PlanOutcome, String> {
        let tools = Self::project_tools(entries);
        let context_json = serde_json::to_string(context).unwrap_or_else(|_| "{}".to_string());
        let body = json!({
            "model": self.config.model,
            "messages": [
                {
                    "role": "system",
                    "content": format!(
                        "You are Nora, Tessera's AI desktop steward. Use the provided desktop entry tools to fulfill the user's request concisely and accurately. Live desktop context: {context_json}"
                    )
                },
                {
                    "role": "user",
                    "content": prompt
                }
            ],
            "tools": tools,
            "tool_choice": "auto"
        });
        let payload = serde_json::to_string(&body).map_err(|e| e.to_string())?;

        let mut stream = TcpStream::connect(&self.config.host_port)
            .map_err(|e| format!("failed to connect to {}: {e}", self.config.host_port))?;
        let _ = stream.set_read_timeout(Some(self.config.timeout));
        let _ = stream.set_write_timeout(Some(self.config.timeout));

        let mut req = format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
            self.config.path,
            self.config.host_port,
            payload.len()
        );
        if let Some(key) = &self.config.api_key {
            req.push_str(&format!("Authorization: Bearer {key}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(&payload);

        stream
            .write_all(req.as_bytes())
            .map_err(|e| format!("failed to write request: {e}"))?;

        let mut raw_response = Vec::new();
        stream
            .read_to_end(&mut raw_response)
            .map_err(|e| format!("failed to read response: {e}"))?;

        let response_body = decode_http_response(&raw_response)?;

        let parsed: Value = serde_json::from_str(&response_body)
            .map_err(|e| format!("invalid JSON response from Nora provider: {e}"))?;
        let message = parsed
            .pointer("/choices/0/message")
            .ok_or_else(|| "provider response missing choices[0].message".to_string())?;

        let content = message
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        if let Some(tool_calls) = message.get("tool_calls").and_then(Value::as_array)
            && !tool_calls.is_empty()
        {
            let mut planned = Vec::with_capacity(tool_calls.len());
            for call in tool_calls {
                let raw_name = call
                    .pointer("/function/name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "tool_call missing function.name".to_string())?;
                let entry_id = raw_name.replace("__", ".");
                let raw_args = call
                    .pointer("/function/arguments")
                    .and_then(Value::as_str)
                    .unwrap_or("{}");
                let params: Value = serde_json::from_str(raw_args)
                    .map_err(|e| format!("invalid tool arguments for '{entry_id}': {e}"))?;
                planned.push(PlannedStep {
                    entry_id,
                    params,
                    rationale: "Planned by LLM provider".to_string(),
                });
            }
            return Ok(PlanOutcome::Steps {
                reply: if content.is_empty() {
                    format!("Executing {} desktop action(s).", planned.len())
                } else {
                    content
                },
                steps: planned,
            });
        }

        Ok(PlanOutcome::Reply(content))
    }
}

fn step(entry_id: &str, params: Value, rationale: &str) -> PlannedStep {
    PlannedStep {
        entry_id: entry_id.to_string(),
        params,
        rationale: rationale.to_string(),
    }
}

fn steps(reply: &str, steps: Vec<PlannedStep>) -> PlanOutcome {
    PlanOutcome::Steps {
        reply: reply.to_string(),
        steps,
    }
}

fn contains_any(lower: &str, raw: &str, ascii: &[&str], unicode: &[&str]) -> bool {
    ascii.iter().any(|needle| lower.contains(needle))
        || unicode.iter().any(|needle| raw.contains(needle))
}

fn extract_percentage(text: &str) -> Option<u8> {
    let mut digits = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if !digits.is_empty() {
            break;
        }
    }
    let parsed: u8 = digits.parse().ok()?;
    Some(parsed.min(100))
}

/// Produce a concise, human-readable summary of the live desktop context.
pub fn summarize_context(context: &DesktopContextSnapshot) -> String {
    let outputs = context.outputs.as_ref().map_or(0, Vec::len);
    let windows = context.windows.as_ref().map_or(0, Vec::len);
    let notifications = context.notifications.as_ref().map_or(0, Vec::len);
    let focused = context
        .focused_window_id
        .map_or_else(|| "none".to_string(), |id| format!("#{}", id.0));
    format!(
        "Desktop context: {outputs} display(s), {windows} window(s) (focused: {focused}), {notifications} active notification(s)."
    )
}

/// Parse an HTTP/1.x response from raw bytes, enforcing 2xx status and
/// decoding `Transfer-Encoding: chunked` payloads cleanly even when multi-byte
/// UTF-8 sequences span chunk boundaries.
pub(crate) fn decode_http_response(raw: &[u8]) -> Result<String, String> {
    let header_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response from Nora provider".to_string())?;
    let head = std::str::from_utf8(&raw[..header_end])
        .map_err(|e| format!("invalid UTF-8 in HTTP response headers: {e}"))?;
    let body = &raw[header_end + 4..];

    let mut lines = head.lines();
    let status_line = lines
        .next()
        .ok_or_else(|| "empty HTTP status line from Nora provider".to_string())?;
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("invalid HTTP status line '{status_line}'"))?;

    let is_chunked = lines.any(|line| {
        line.split_once(':').is_some_and(|(k, v)| {
            k.trim().eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
        })
    });

    let decoded_bytes = if is_chunked {
        decode_chunked_body(body)?
    } else {
        body.to_vec()
    };
    let decoded = String::from_utf8(decoded_bytes)
        .map_err(|e| format!("invalid UTF-8 in Nora provider response body: {e}"))?;

    if !(200..300).contains(&status_code) {
        let preview: String = decoded.chars().take(200).collect();
        return Err(format!(
            "Nora provider returned HTTP {status_code}: {preview}"
        ));
    }
    Ok(decoded)
}

fn decode_chunked_body(mut rest: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let crlf = rest
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| "truncated chunk size in HTTP response".to_string())?;
        let size_line = std::str::from_utf8(&rest[..crlf])
            .map_err(|_| "invalid UTF-8 in HTTP chunk size".to_string())?;
        let hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex, 16)
            .map_err(|_| format!("invalid chunk size '{hex}' in HTTP response"))?;
        let after_size = &rest[crlf + 2..];
        if size == 0 {
            break;
        }
        if after_size.len() < size {
            return Err("truncated chunk payload in HTTP response".to_string());
        }
        out.extend_from_slice(&after_size[..size]);
        rest = after_size[size..]
            .strip_prefix(b"\r\n")
            .ok_or_else(|| "missing CRLF after HTTP chunk".to_string())?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_response_decodes_plain_chunked_and_rejects_errors() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ok\":true}";
        assert_eq!(decode_http_response(plain).unwrap(), "{\"ok\":true}");

        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{\"ok\"\r\n6\r\n:true}\r\n0\r\n\r\n";
        assert_eq!(decode_http_response(chunked).unwrap(), "{\"ok\":true}");

        // Split a 3-byte UTF-8 Chinese character ("好" = E5 A5 BD) across chunk boundaries.
        let mut split_utf8 = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n".to_vec();
        split_utf8.extend_from_slice(&[0xE5, 0xA5]);
        split_utf8.extend_from_slice(b"\r\n1\r\n");
        split_utf8.extend_from_slice(&[0xBD]);
        split_utf8.extend_from_slice(b"\r\n0\r\n\r\n");
        assert_eq!(decode_http_response(&split_utf8).unwrap(), "好");

        let err = b"HTTP/1.1 401 Unauthorized\r\n\r\nbad api key";
        let msg = decode_http_response(err).unwrap_err();
        assert!(msg.contains("401") && msg.contains("bad api key"), "{msg}");
    }

    #[test]
    fn openai_tool_projection_covers_entire_entry_catalog() {
        let catalog = tessera_protocol::entry_catalog();
        let tools = OpenAiCompatibleProvider::project_tools(&catalog);
        assert_eq!(tools.len(), catalog.len());
        for tool in &tools {
            let name = tool
                .pointer("/function/name")
                .and_then(Value::as_str)
                .unwrap();
            assert!(
                !name.contains('.'),
                "OpenAI tool name '{name}' must not contain dots"
            );
        }
    }
}
