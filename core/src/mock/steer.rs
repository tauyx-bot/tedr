use super::*;

pub(super) fn finish(r: &V, native: &str, reply: impl Fn(V), event: impl Fn(&str, V)) {
    let pi = r["type"] == "steer";
    let p = &r["params"];
    if pi {
        if r["message"] == "pi-handled" {
            reply(json!({"disposition":"handled"}));
            return;
        }
        assert_eq!(r["message"], "follow");
        reply(json!({"disposition":"queued"}));
        emit(json!({"type":"message_start","message":{"role":"user","timestamp":22}}));
        emit(json!({"type":"message_end","message":{"role":"assistant","content":"after"}}));
        emit(json!({"type":"agent_end"}));
    } else {
        assert_eq!(p["expectedTurnId"], "active");
        assert_eq!(p["threadId"], native);
        assert!(p["clientUserMessageId"].is_string());
        assert_eq!(p["input"][0]["text"], "follow");
        reply(json!({"turnId":"active"}));
        event(
            "item/completed",
            json!({"item":{"type":"agentMessage","id":"last","phase":"final_answer","text":"after"}}),
        );
        event("turn/completed", json!({"turn":{"status":"completed"}}));
    }
}

pub(super) fn begin(
    pi: bool,
    codex: bool,
    native: &str,
    reply: impl Fn(V),
    event: impl Fn(&str, V),
) {
    if pi {
        reply(json!({}));
        emit(json!({"type":"agent_start"}));
        emit(json!({"type":"message_start","message":{"role":"user","timestamp":11}}));
        emit(json!({"type":"message_end","message":{"role":"assistant","content":"before"}}));
    } else if codex {
        reply(json!({"turn":{"id":"active"}}));
        event(
            "item/completed",
            json!({"item":{"type":"agentMessage","id":"first","phase":"commentary","text":"before"}}),
        );
    } else {
        event(
            "session/update",
            json!({"sessionId":native,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"before"}}}),
        );
    }
}
