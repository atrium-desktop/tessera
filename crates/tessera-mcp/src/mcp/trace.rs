//! Optional diagnostics. Never serialize request arguments, bearer data, pixels,
//! titles, IDs, paths or free-form platform errors to the diagnostic stream.
use serde_json::{Value, json};
use std::io::Write;
use std::time::Instant;

pub(super) struct Trace {
    origin: Instant,
    sequence: u64,
}

impl Trace {
    pub(super) fn from_env() -> Option<Self> {
        (std::env::var_os("TESSERA_MCP_TRACE").as_deref() == Some(std::ffi::OsStr::new("1"))).then(
            || Self {
                origin: Instant::now(),
                sequence: 0,
            },
        )
    }

    pub(super) fn record(
        &mut self,
        request: &Value,
        response: &Value,
        start: Instant,
        ready: Instant,
        written: bool,
    ) {
        let finished = Instant::now();
        let Some(mut event) = classify(request, response) else {
            return;
        };
        self.sequence += 1;
        event["format"] = json!("tessera-mcp-v1");
        event["seq"] = json!(self.sequence);
        event["start_us"] = json!(start.duration_since(self.origin).as_micros());
        event["call_us"] = json!(ready.duration_since(start).as_micros());
        event["write_us"] = json!(finished.duration_since(ready).as_micros());
        event["written"] = json!(written);
        let _ = writeln!(std::io::stderr().lock(), "{event}");
    }
}

fn classify(request: &Value, response: &Value) -> Option<Value> {
    if request["method"] != "tools/call" {
        return None;
    }
    let tool = request.pointer("/params/name")?.as_str()?;
    if !tool.starts_with("interaction_domain_") || !crate::tools::known_tool(tool) {
        return None;
    }
    let result = &response["result"];
    let content = &result["structuredContent"];
    let status = if result["isError"] != false {
        "error"
    } else {
        match tool {
            "interaction_domain_act" => content["disposition"].as_str(),
            "interaction_domain_lookup" => content["disposition"]["status"].as_str(),
            "interaction_domain_wait" => content["outcome"]["status"].as_str(),
            _ => Some("ok"),
        }
        .unwrap_or("invalid")
    };
    let outcome = match status {
        "ok" | "dispatched" | "refused" | "pending" | "unknown" | "uncertain" | "matched"
        | "gap" | "timeout" | "cancelled" | "error" => status,
        _ => "invalid",
    };
    let mut event = json!({"tool":tool,"outcome":outcome});
    if tool == "interaction_domain_capture" && outcome == "ok" {
        event["image_bytes"] = json!(content["image_bytes"].as_u64());
        event["attached"] = json!(content["image_attached"].as_bool());
    }
    if outcome == "refused" {
        let refusal = if tool == "interaction_domain_lookup" {
            &content["disposition"]["refusal"]
        } else {
            &content["refusal"]
        };
        // Decode the typed union first. A free-form reason or detail must never escape.
        if let Ok(typed) =
            serde_json::from_value::<tessera_protocol::ActorActionRefusal>(refusal.clone())
        {
            event["refusal"] = json!(typed)["reason"].clone();
        }
    }
    Some(event)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_projects_only_known_tools_and_typed_outcomes() {
        let mut request = json!({"id":"secret","method":"tools/call","params":{
            "name":"interaction_domain_act", "arguments":{"text":"secret","observation_token":"secret"}}});
        let mut response = json!({"result":{"isError":false,"structuredContent":{
            "disposition":"refused","refusal":{"reason":"unsupported_input","detail":"secret"},
            "view_cursor":"secret","image_path":"secret","title":"secret"}}});
        assert_eq!(
            classify(&request, &response).unwrap(),
            json!({"tool":"interaction_domain_act","outcome":"refused","refusal":"unsupported_input"})
        );
        response["result"]["structuredContent"]["refusal"]["reason"] = json!("secret");
        assert!(
            classify(&request, &response)
                .unwrap()
                .get("refusal")
                .is_none()
        );
        response["result"]["structuredContent"]["disposition"] = json!("secret");
        assert_eq!(classify(&request, &response).unwrap()["outcome"], "invalid");
        response["result"]["isError"] = json!(true);
        assert_eq!(classify(&request, &response).unwrap()["outcome"], "error");
        request["params"]["name"] = json!("interaction_domain_secret");
        assert!(classify(&request, &response).is_none());
    }

    #[test]
    fn trace_distinguishes_lookup_wait_and_pixel_delivery() {
        for (tool, content, expected) in [
            (
                "interaction_domain_lookup",
                json!({"disposition":{"status":"uncertain","reason":"secret"}}),
                "uncertain",
            ),
            (
                "interaction_domain_wait",
                json!({"outcome":{"status":"gap","reason":"secret"}}),
                "gap",
            ),
            (
                "interaction_domain_capture",
                json!({"image_bytes":42,"image_attached":true,"image_path":"secret"}),
                "ok",
            ),
        ] {
            let req = json!({"method":"tools/call","params":{"name":tool}});
            let res = json!({"result":{"isError":false,"structuredContent":content}});
            let event = classify(&req, &res).unwrap();
            assert_eq!(event["outcome"], expected);
            assert!(!event.to_string().contains("secret"));
            if expected == "ok" {
                assert_eq!(event["image_bytes"], 42);
                assert_eq!(event["attached"], true);
            }
        }
    }
}
