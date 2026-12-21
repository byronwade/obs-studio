//! Schemas shared by the Studio gateway, external stdio proxy and AI catalog.
use serde_json::{json, Value};
pub fn validate_studio_tool(name: &str, args: &Value) -> Result<(), String> {
    if let Some(tool) = studio_tools().iter().find(|t| t["name"] == name) {
        if !jsonschema::is_valid(&tool["inputSchema"], args) {
            return Err("Invalid Studio tool arguments".into());
        }
    }
    Ok(())
}
pub fn studio_tools() -> Vec<Value> {
    let specs = [
        (
            "watchdog_status",
            "Inspect current production alerts.",
            json!({}),
            vec![],
        ),
        (
            "handle_watchdog_alert",
            "Acknowledge, snooze or fix an active alert.",
            json!({"id":{"type":"string"},"action":{"enum":["ack","snooze_10m","snooze_session","fix"]}}),
            vec!["id", "action"],
        ),
        (
            "add_session_marker",
            "Add a session marker or clip mark on the recording clock.",
            json!({"title":{"type":"string","maxLength":120,"pattern":"^[^\\r\\n]*$"},"kind":{"enum":["marker","clip_mark"]},"timestamp_s":{"type":"number","minimum":0}}),
            vec!["title"],
        ),
        (
            "list_session_markers",
            "List markers on the original source clock.",
            json!({}),
            vec![],
        ),
        (
            "set_hide_screen",
            "Hide display and window capture while camera and microphone stay live.",
            json!({"enabled":{"type":"boolean"}}),
            vec!["enabled"],
        ),
        (
            "set_takeover",
            "Set or clear a program takeover.",
            json!({"kind":{"enum":["none","brb","starting_soon","custom"]},"title":{"type":"string","maxLength":120},"media_path":{"type":"string"}}),
            vec!["kind"],
        ),
        (
            "play_sound",
            "Play or toggle a configured soundboard pad.",
            json!({"id":{"type":"string"}}),
            vec!["id"],
        ),
        (
            "stop_sounds",
            "Stop every soundboard pad.",
            json!({}),
            vec![],
        ),
        (
            "run_clean_cut",
            "Queue an automatic derived Clean Cut or Condensed output; originals remain read-only.",
            json!({"file":{"type":"string"},"mode":{"enum":["clean","condensed"]},"target_seconds":{"type":"number","exclusiveMinimum":0},"markers_file":{"type":"string"},"markers":{"type":"array","maxItems":10000,"items":{"type":"object","properties":{"id":{"type":"string"},"timestamp_s":{"type":"number","minimum":0},"title":{"type":"string","maxLength":120},"kind":{"enum":["marker","clip_mark"]},"source":{"type":"string"}},"required":["timestamp_s"],"additionalProperties":false}}}),
            vec!["file"],
        ),
    ];
    specs.into_iter().map(|(name, description, properties, required)| json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})).collect()
}
