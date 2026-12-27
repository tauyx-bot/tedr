use anyhow::Result;
use serde_json::{Value as V, json};
use std::io::{self, BufRead, Write};
use tedr_core::providers::text;
fn emit(v: V) {
    println!("{v}");
    io::stdout().flush().unwrap();
}
pub fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.get(2).map(String::as_str) == Some("cursor-cli") {
        anyhow::ensure!(args.get(3).map(String::as_str) == Some("--resume"));
        let native = uuid::Uuid::parse_str(&args[4])?;
        let input = io::read_to_string(io::stdin().lock())?;
        if input.trim() == "reject" {
            emit(json!({"type":"result","is_error":true,"result":"rejected"}));
            return Ok(());
        }
        emit(json!({"type":"result","result":format!("{native}:{}",input.trim())}));
        return Ok(());
    }
    let mut native = uuid::Uuid::new_v4().to_string();
    let mut effort = "medium".to_string();
    for line in io::stdin().lock().lines() {
        let r: V = serde_json::from_str(&line?)?;
        let p = &r["params"];
        let id = &r["id"];
        let pi = r.get("type").is_some();
        let method = if pi {
            text(&r["type"])
        } else {
            text(&r["method"])
        };
        let reply = |data: V| {
            if pi {
                emit(json!({"type":"response","command":method,"id":id,"success":true,"data":data}))
            } else {
                emit(json!({"jsonrpc":"2.0","id":id,"result":data}))
            }
        };
        let event = |name: &str, data: V| emit(json!({"method":name,"params":data}));
        match method {
            "initialized" => {}
            "initialize" => {
                reply(json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true}}))
            }
            "thread/list" => reply(json!({"data":[]})),
            "thread/resume" | "thread/start" => {
                if let Some(n) = p["threadId"].as_str() {
                    native = n.into();
                }
                if native == "occupied" {
                    emit(
                        json!({"id":id,"error":{"message":"thread occupied already has an active writer"}}),
                    );
                    continue;
                }
                reply(json!({"thread":{"id":native},"model":"fixture","reasoningEffort":effort}));
            }
            "model/list" => reply(
                json!({"data":[{"id":"fixture","displayName":"Fixture Codex","supportedReasoningEfforts":[{"reasoningEffort":"medium"},{"reasoningEffort":"high"}]},{"id":"long-fixture","displayName":"Fixture Codex Extended Context Very Long Model Name For Truncation"}]}),
            ),
            "get_available_models" => reply(
                json!({"models":[{"provider":"fixture","id":"deepseek-test","name":"DeepSeek","reasoning":true}]}),
            ),
            "cursor/list_available_models" => {
                reply(json!({"models":[{"value":"fixture","name":"Fixture Cursor"}]}))
            }
            "set_thinking_level" => {
                effort = text(&r["level"]).into();
                reply(json!({}));
            }
            "switch_session" => {
                native = text(&r["sessionPath"]).into();
                reply(json!({}));
            }
            "get_state" => reply(
                json!({"sessionFile":native,"model":{"provider":"fixture","id":"deepseek-test"},"thinkingLevel":effort}),
            ),
            "session/new" | "session/load" => {
                if let Some(id) = p["sessionId"].as_str() {
                    native = id.to_owned();
                }
                reply(json!({"sessionId":native,"models":{"currentModelId":"fixture"}}));
            }
            "turn/start" | "prompt" | "session/prompt" => {
                let msg = r["message"]
                    .as_str()
                    .or(p["input"][0]["text"].as_str())
                    .unwrap_or(text(&p["prompt"][0]["text"]));
                let codex = method == "turn/start";
                if msg == "reject" {
                    emit(json!({"id":id,"error":{"message":"rejected"}}));
                    continue;
                }
                if codex {
                    reply(json!({"turn":{"id":"t"}}));
                } else if pi {
                    reply(json!({}));
                }
                if msg == "hold" {
                    continue;
                }
                if codex && matches!(msg, "请整理本轮修改" | "生成长回复") {
                    let short = msg == "请整理本轮修改";
                    if short {
                        let gate=std::path::PathBuf::from(std::env::var_os("TEDR_RUST_HOME").unwrap()).join("prompt-sampled");
                        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(10);
                        while !gate.exists(){
                            anyhow::ensure!(std::time::Instant::now()<deadline,"prompt sampling timed out");
                            std::thread::sleep(std::time::Duration::from_millis(20));
                        }
                    }
                    let delta = if short {
                        "短回复".to_owned()
                    } else {
                        "完整回复。\n\n".repeat(25) + "最后一段"
                    };
                    event(
                        "item/agentMessage/delta",
                        json!({"itemId":"a","delta":delta}),
                    );
                    std::thread::sleep(std::time::Duration::from_millis(1600));
                    if !short {
                        event(
                            "item/agentMessage/delta",
                            json!({"itemId":"a","delta":"\n\n新内容"}),
                        );
                    }
                    event("turn/completed", json!({"turn":{"status":"completed"}}));
                    continue;
                }
                if msg == "approval" {
                    std::thread::sleep(std::time::Duration::from_millis(600));
                    emit(
                        json!({"id":900,"method":"item/commandExecution/requestApproval","params":{"command":"cargo check"}}),
                    );
                    continue;
                }
                if msg == "patch-approval" {
                    emit(
                        json!({"id":902,"method":"item/fileChange/requestApproval","params":{"changes":[{"path":"src/main.rs","diff":"@@ -1 +1 @@\n-old\n+new"}],"availableDecisions":["accept","decline"]}}),
                    );
                    continue;
                }
                if msg == "question" {
                    emit(
                        json!({"id":901,"method":"item/tool/requestUserInput","params":{"questions":[{"id":"q","question":"分支","options":[{"label":"main"}]},{"id":"tests","question":"测试范围","multiSelect":true,"options":[{"label":"单元"},{"label":"窗口"}]},{"id":"note","question":"说明"}]}}),
                    );
                    continue;
                }
                if msg == "rich" {
                    event(
                        "item/completed",
                        json!({"item":{"type":"fileChange","id":"change","changes":[{"path":"src/main.rs","diff":"@@ -1 +1 @@\n-old\n+new"}]}}),
                    );
                }
                let parts = if msg == "stream" {
                    (0..12).map(|n| format!("part{n}\n")).collect()
                } else if msg == "rich" {
                    vec!["## 示例\n\n```rust\nfn main() {}\n```\n\n".repeat(12) + "END-RICH"]
                } else {
                    vec![format!("模拟回复 42：{msg}")]
                };
                for delta in parts {
                    if msg == "stream" {
                        std::thread::sleep(std::time::Duration::from_millis(8));
                    }
                    if codex {
                        event(
                            "item/agentMessage/delta",
                            json!({"itemId":"a","delta":delta}),
                        );
                    } else if pi {
                        emit(
                            json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":delta}}),
                        );
                    } else {
                        event(
                            "session/update",
                            json!({"sessionId":native,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":delta}}}),
                        );
                    }
                }
                if codex {
                    event("turn/completed", json!({"turn":{"status":"completed"}}));
                } else if pi {
                    emit(json!({"type":"agent_end"}));
                } else {
                    reply(json!({"stopReason":"end_turn"}));
                }
            }
            "turn/interrupt" => {
                reply(json!({}));
                event("turn/completed", json!({"turn":{"status":"interrupted"}}));
            }
            "" if r.get("result").is_some() => {
                if id == 901 {
                    anyhow::ensure!(
                        r["result"]["answers"]
                            == json!({"q":{"answers":["main"]},"tests":{"answers":["单元","窗口"]},"note":{"answers":["本地验证"]}})
                    );
                    event(
                        "item/agentMessage/delta",
                        json!({"itemId":"a","delta":"已收到三项回答"}),
                    );
                }
                event("turn/completed", json!({"turn":{"status":"completed"}}));
            }
            _ => reply(json!({})),
        }
    }
    Ok(())
}
