use super::{events::Event, *};
pub(super) fn event(v: &V) -> Event {
    let method = text(&v["type"]);
    match method {
        "extension_ui_request" => Event::interaction(method, &v["id"], v),
        "agent_end" if v["willRetry"] != true => Event::completed(text(&v["error"])),
        "message_update" => {
            let x = &v["assistantMessageEvent"];
            Event::delta(x["type"] == "thinking_delta", text(&x["delta"]), "")
        }
        "tool_execution_start" | "tool_execution_end" => Event::tool(method, v),
        _ => Event::Ignore,
    }
}
