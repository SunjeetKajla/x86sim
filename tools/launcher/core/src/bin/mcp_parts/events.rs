//! x86sim mcp: events, what happened on a phone since the last look (x86sim_core::events)
use serde_json::{json, Value};
use std::time::Duration;
use x86sim_core::{events, instance};

pub fn tools(phone: &Value) -> Vec<Value> {
    vec![json!({"name": "events", "description": "What happened on the phone, in order, which a snapshot taken now no longer shows: pages that came up (screen), alerts with their text and buttons, short messages that went by themselves (toast), the keyboard, notification banners, apps started and ended (exit says how: a crash's signal), and the requests of apps net_capture records. The last minute by default; since: an earlier answer's `next` (only what is new), or a time back (30s, 5m). wait_s: wait that long for something to happen. Use it after an action whose message may be gone already, or when the screen is not what you expected.",
        "inputSchema": {"type": "object", "properties": {"phone": phone, "since": {"type": "string"},
            "kinds": {"type": "array", "items": {"type": "string", "enum": events::KINDS}, "description": "only these (default: all)"},
            "wait_s": {"type": "number"}, "json": {"type": "boolean", "description": "records instead of lines"}}}})]
}

/// A call of its tool (mod.rs FAMILIES asks it for no other)
pub fn call(a: &Value, phone: &dyn Fn() -> anyhow::Result<instance::Instance>) -> Option<anyhow::Result<(String, Option<Value>)>> {
    Some((|| {
        let kinds: Vec<String> = a["kinds"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
        let since = a["since"].as_str().map(str::to_string).or_else(|| a["since"].as_f64().map(|f| f.to_string())).unwrap_or_default();
        let wait = Duration::from_secs_f64(a["wait_s"].as_f64().unwrap_or(0.0).clamp(0.0, 120.0));
        let e = events::events(&phone()?, &events::Query::of(&since, &kinds)?, wait);
        Ok((e.text(), a["json"].as_bool().unwrap_or(false).then(|| serde_json::to_value(&e)).transpose()?))
    })())
}
