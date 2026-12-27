use super::{events::Event, *};
pub(super) fn event(v: &V, native: &str, turn: &str) -> Event {
    let p = &v["params"];
    if p["threadId"].as_str().is_some_and(|s| s != native) {
        return Event::Ignore;
    }
    let method = text(&v["method"]);
    let incoming = p["turnId"].as_str().or(p["turn"]["id"].as_str());
    if !turn.is_empty() && incoming.is_some_and(|id| id != turn) {
        return Event::Ignore;
    }
    if v.get("id").is_some() && !method.is_empty() {
        return Event::interaction(method, &v["id"], p);
    }
    match method {
        "turn/completed" => Event::Completed {
            interrupted: p["turn"]["status"] == "interrupted",
            error: text(&p["turn"]["error"]["message"]).into(),
            result: None,
        },
        "thread/tokenUsage/updated" => {
            let u = &p["tokenUsage"];
            Event::Usage(tedr_protocol::Usage {
                used: u["last"]["totalTokens"].as_f64().unwrap_or_default(),
                limit: u["modelContextWindow"].as_f64().unwrap_or_default(),
            })
        }
        "item/agentMessage/delta" => Event::delta(false, text(&p["delta"]), text(&p["itemId"])),
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" | "item/plan/delta" => {
            Event::delta(true, text(&p["delta"]), text(&p["itemId"]))
        }
        "item/started" | "item/completed" => Event::tool(method, &p["item"]),
        _ => Event::Ignore,
    }
}
