use anyhow::Result;
use serde_json::{Value as V, json};
use std::io::{self, BufRead, Write};
use tedr_core::providers::text;
fn emit(v: V) {
    println!("{v}");
    io::stdout().flush().unwrap();
}
pub fn run() -> Result<()> {
    let mut native = uuid::Uuid::new_v4().to_string();
    let mut effort = "medium".to_string();
    let mut extension = None;
    let mut permission = None;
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
                if native == "slow" {
                    std::thread::sleep(std::time::Duration::from_secs(4));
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
            "cursor/list_available_models" => reply(
                json!({"models":[{"value":"fixture","name":"Fixture Cursor"},{"value":"reasoner","name":"Cursor Reasoner","configOptions":[{"category":"thought_level","options":[{"value":"low"},{"value":"medium"},{"value":"high"}]}]}]}),
            ),
            "session/set_config_option" => {
                if p["configId"] == "effort" || p["value"] == "reasoner" {
                    let level = if p["configId"] == "effort" {
                        text(&p["value"])
                    } else {
                        "medium"
                    };
                    reply(
                        json!({"configOptions":[{"id":"model","category":"model","currentValue":"reasoner"},
                        {"id":"effort","category":"thought_level","currentValue":level,"options":[
                            {"value":"low"},{"value":"high"}]}]}),
                    );
                } else {
                    reply(
                        json!({"configOptions":[{"id":"model","category":"model","currentValue":"fixture"}]}),
                    );
                }
            }
            "set_thinking_level" => {
                effort = text(&r["level"]).into();
                reply(json!({}));
            }
            "switch_session" => {
                native = text(&r["sessionPath"]).into();
                reply(json!({}));
            }
            "get_state" => {
                let resume = extension.take();
                if resume == Some("pi-compact") {
                    emit(json!({"type":"auto_compaction_start"}));
                    emit(
                        json!({"type":"auto_compaction_end","willRetry":true,"result":{"summary":"short","tokensBefore":1200}}),
                    );
                } else if let Some(restart) = resume {
                    if restart == "pi-resume" {
                        emit(json!({"type":"agent_start"}));
                    }
                    for kind in ["message_start", "message_end"] {
                        emit(
                            json!({"type":kind,"message":{"role":"custom","customType":"note","content":"Indexed","display":true,"timestamp":7}}),
                        );
                    }
                }
                reply(
                    json!({"sessionFile":native,"model":{"provider":"fixture","id":"deepseek-test"},"thinkingLevel":effort,"isStreaming":false,"isCompacting":false}),
                );
                if resume == Some("pi-resume") {
                    std::thread::sleep(std::time::Duration::from_millis(80));
                    emit(
                        json!({"type":"message_end","message":{"role":"assistant","content":"resumed"}}),
                    );
                    emit(json!({"type":"agent_settled"}));
                }
            }
            "session/new" | "session/load" => {
                if let Some(id) = p["sessionId"].as_str() {
                    native = id.to_owned();
                }
                if native == "anonymous-history" {
                    for id in [Some("before"), None] {
                        event(
                            "session/update",
                            json!({"sessionId":native,"update":{"sessionUpdate":"user_message_chunk","messageId":id,"content":{"type":"text","text":"untrusted"}}}),
                        );
                    }
                }
                if native == "long-replay" {
                    for i in 0..300 {
                        event(
                            "session/update",
                            json!({"sessionId":native,"update":{
                                "sessionUpdate":if i%2==0 {"user_message_chunk"} else {"agent_message_chunk"},
                                "messageId":format!("msg-{i}"),"content":{"type":"text","text":format!("replay-{i}")}
                            }}),
                        );
                    }
                    event(
                        "session/update",
                        json!({"sessionId":"foreign","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"foreign"}}}),
                    );
                    for (session, model) in [(native.as_str(), "reasoner"), ("foreign", "wrong")] {
                        event(
                            "session/update",
                            json!({"sessionId":session,"update":{"sessionUpdate":"config_option_update","configOptions":[
                            {"id":"model","category":"model","currentValue":model},
                            {"id":"effort","category":"thought_level","currentValue":"high","options":[]}]}}),
                        );
                    }
                    reply(json!({"sessionId":native}));
                    continue;
                }
                if method == "session/load" {
                    event(
                        "session/update",
                        json!({"sessionId":native,"update":{"sessionUpdate":"config_option_update","configOptions":[
                        {"id":"model","currentValue":"stale"},{"id":"thought_level","currentValue":"high"}]}}),
                    );
                }
                reply(
                    json!({"sessionId":native,"models":{"currentModelId":"fixture"},"configOptions":[{"id":"model","category":"model","currentValue":"fixture"}]}),
                );
            }
            "turn/start" | "prompt" | "session/prompt" => {
                let msg = r["message"]
                    .as_str()
                    .or(p["input"][0]["text"].as_str())
                    .unwrap_or(text(&p["prompt"][0]["text"]));
                let codex = method == "turn/start";
                if msg == "（图片）" {
                    let ok = if codex {
                        p["input"][1]["type"] == "localImage"
                            || text(&p["input"][1]["url"])
                                .starts_with("data:image/png;base64,iVBOR")
                    } else {
                        let image = if pi { &r["images"][0] } else { &p["prompt"][1] };
                        image["type"] == "image"
                            && image["mimeType"] == "image/png"
                            && text(&image["data"]).starts_with("iVBOR")
                    };
                    assert!(ok, "missing prompt image");
                }
                if method == "session/prompt" && msg == "ask-permission" {
                    permission = Some(id.clone());
                    emit(
                        json!({"jsonrpc":"2.0","id":911,"method":"session/request_permission","params":{
                            "sessionId":native,"toolCall":{"toolCallId":"shell","title":"list"},
                            "options":[{"optionId":"no","kind":"reject_once","name":"拒绝"}]
                        }}),
                    );
                    continue;
                }
                if msg == "hold-first-send" {
                    let gate =
                        std::path::PathBuf::from(std::env::var_os("TEDR_RUST_HOME").unwrap())
                            .join("release-first-send");
                    let start = std::time::Instant::now();
                    while !gate.exists() && start.elapsed().as_secs() < 10 {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                }
                if msg == "reject" {
                    emit(json!({"id":id,"error":{"message":"rejected"}}));
                    continue;
                }
                if pi && msg == "pi-handled" {
                    reply(json!({"disposition":"handled"}));
                    continue;
                }
                if codex {
                    reply(json!({"turn":{"id":uuid::Uuid::new_v4().to_string()}}));
                } else if pi {
                    reply(json!({}));
                    if msg == "桌面继续" {
                        emit(
                            json!({"type":"message_start","message":{"role":"user","timestamp":9001}}),
                        );
                    }
                }
                if pi
                    && let Some(case) = ["pi-note", "pi-resume", "pi-compact"]
                        .into_iter()
                        .find(|s| *s == msg)
                {
                    extension = Some(case);
                    emit(json!({"type":"agent_start"}));
                    if case == "pi-compact" {
                        emit(
                            json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"context full"}}),
                        );
                    }
                    emit(json!({"type":"agent_settled"}));
                    continue;
                }
                if pi
                    && matches!(
                        msg,
                        "pi-recovered" | "pi-failed" | "pi-aborted" | "pi-error"
                    )
                {
                    emit(json!({"type":"agent_start"}));
                    emit(
                        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"部分结果"}],"errorMessage":"initial failure","stopReason":if msg=="pi-aborted"{"aborted"}else{"error"}}}),
                    );
                    if matches!(msg, "pi-recovered" | "pi-failed") {
                        emit(json!({"type":"auto_compaction_start"}));
                        emit(
                            json!({"type":"auto_compaction_end","willRetry":true,"result":{"summary":"压缩摘要","tokensBefore":1200,"estimatedTokensAfter":400}}),
                        );
                        emit(json!({"type":"auto_retry_start","attempt":1}));
                        emit(
                            json!({"type":"auto_retry_end","success":msg=="pi-recovered","finalError":"retry exhausted"}),
                        );
                    }
                    emit(json!({"type":"agent_settled"}));
                    continue;
                }
                if codex && msg == "helper-results" {
                    event(
                        "item/started",
                        json!({"item":{"type":"collabAgentToolCall","id":"spawn","tool":"spawnAgent","prompt":"检查导入"}}),
                    );
                    event(
                        "item/completed",
                        json!({"item":{"type":"collabAgentToolCall","id":"spawn","tool":"spawnAgent","receiverThreadIds":["first"]}}),
                    );
                    event(
                        "item/started",
                        json!({"item":{"type":"collabAgentToolCall","id":"wait","tool":"wait","receiverThreadIds":["first","second"]}}),
                    );
                    event(
                        "item/completed",
                        json!({"item":{"type":"collabAgentToolCall","id":"wait","tool":"wait","receiverThreadIds":[],"agentsStates":{"first":{"status":"completed","message":"导入正常"}}}}),
                    );
                    let body = r#"<subagent_notification>{"agent_id":"second","agent_nickname":"检查配置","status":{"completed":"配置正常"}}</subagent_notification>"#;
                    for method in ["item/started", "item/completed"] {
                        event(
                            method,
                            json!({"item":{"type":"userMessage","id":"notification","content":[{"type":"text","text":body}]}}),
                        );
                    }
                    event(
                        "item/completed",
                        json!({"item":{"type":"agentMessage","id":"answer","text":"检查完成","phase":"final_answer"}}),
                    );
                    event("turn/completed", json!({"turn":{"status":"completed"}}));
                    continue;
                }
                if codex && msg.starts_with("retry-write-") {
                    let delta = |id: &str, body: &str| {
                        event("item/agentMessage/delta", json!({"itemId":id,"delta":body}))
                    };
                    let complete = |id: &str, body: &str| {
                        event(
                            "item/completed",
                            json!({"item":{"type":"agentMessage","id":id,"text":body}}),
                        )
                    };
                    complete("commentary", "Checking files.");
                    delta("draft", "Partial reply");
                    match msg {
                        "retry-write-explicit" => {
                            event("error", json!({"willRetry":true}));
                            delta("second", "Partial buffered draft");
                            event("error", json!({"willRetry":true}));
                            complete("final", "Final answer");
                            complete("draft", "late");
                            delta("second", "late");
                        }
                        "retry-write-async" => {
                            event(
                                "item/completed",
                                json!({"item":{"type":"agentMessage","id":"async","delivery":"async","text":"Async note"}}),
                            );
                            delta("draft", " continued");
                        }
                        _ => {
                            if msg.ends_with("steer") {
                                event(
                                    "item/started",
                                    json!({"item":{"type":"userMessage","id":"steer"}}),
                                );
                            }
                            delta("final", "New");
                            delta("final", " answer");
                            complete("final", "Final answer");
                        }
                    }
                    event("turn/completed", json!({"turn":{"status":"completed"}}));
                    continue;
                }
                if codex && msg.starts_with("retry-stop-") {
                    event(
                        "item/started",
                        json!({"item":{"type":"agentMessage","id":"draft"}}),
                    );
                    event(
                        "item/agentMessage/delta",
                        json!({"itemId":"draft","delta":"Partial reply"}),
                    );
                    if msg.contains("announced") {
                        event(
                            "error",
                            json!({"willRetry":true,"error":{"message":"Reconnecting... 1/5"}}),
                        );
                    }
                    if msg.ends_with("reasoning") {
                        event(
                            "item/started",
                            json!({"item":{"type":"reasoning","id":"think","summary":[]}}),
                        );
                        event(
                            "item/reasoning/summaryTextDelta",
                            json!({"itemId":"think","delta":"Thinking"}),
                        );
                    }
                    event(
                        "item/started",
                        json!({"item":{"type":"agentMessage","id":"retry"}}),
                    );
                    let end = if msg.ends_with("failed") {
                        json!({"status":"failed","error":{"message":"retry exhausted"}})
                    } else {
                        json!({"status":"interrupted"})
                    };
                    event("turn/completed", json!({"turn":end}));
                    continue;
                }
                if msg == "turn-contract" {
                    if codex {
                        event(
                            "item/plan/delta",
                            json!({"itemId":"steps","delta":"计划草稿"}),
                        );
                        event(
                            "item/completed",
                            json!({"item":{"type":"plan","id":"steps","text":"检查并验证"}}),
                        );
                        event(
                            "error",
                            json!({"willRetry":true,"error":{"message":"temporary"}}),
                        );
                        event(
                            "thread/tokenUsage/updated",
                            json!({"tokenUsage":{"last":{"totalTokens":1200},"total":{"totalTokens":2000}}}),
                        );
                        event(
                            "item/started",
                            json!({"item":{"type":"contextCompaction","id":"cc"}}),
                        );
                        event(
                            "thread/tokenUsage/updated",
                            json!({"tokenUsage":{"last":{"totalTokens":1500},"total":{"totalTokens":3500}}}),
                        );
                        event(
                            "thread/tokenUsage/updated",
                            json!({"tokenUsage":{"last":{"totalTokens":400},"total":{"totalTokens":3500}}}),
                        );
                        event("thread/compacted", json!({}));
                        event(
                            "item/completed",
                            json!({"item":{"type":"contextCompaction","id":"cc"}}),
                        );
                        event("thread/compacted", json!({}));
                        event(
                            "item/reasoning/summaryTextDelta",
                            json!({"itemId":"why","delta":"摘要草稿"}),
                        );
                        event(
                            "item/completed",
                            json!({"item":{"type":"reasoning","id":"why","summary":["检查输入"]}}),
                        );
                        event(
                            "item/reasoning/summaryTextDelta",
                            json!({"itemId":"why","delta":"迟到"}),
                        );
                        event(
                            "item/reasoning/summaryTextDelta",
                            json!({"itemId":"why2","delta":"检查输出"}),
                        );
                        event(
                            "item/completed",
                            json!({"item":{"type":"reasoning","id":"why2","summary":[]}}),
                        );
                        for (key, phase, body) in [
                            ("first", "commentary", "开始检查"),
                            ("last", "final_answer", "校验完成"),
                        ] {
                            event(
                                "item/started",
                                json!({"item":{"type":"agentMessage","id":key,"phase":phase}}),
                            );
                            event(
                                "item/agentMessage/delta",
                                json!({"itemId":key,"delta":"待校正"}),
                            );
                            event(
                                "item/completed",
                                json!({"item":{"type":"agentMessage","id":key,"phase":phase,"text":body}}),
                            );
                            event(
                                "item/agentMessage/delta",
                                json!({"itemId":key,"delta":"迟到"}),
                            );
                            if key == "first" {
                                event(
                                    "item/completed",
                                    json!({"item":{"type":"commandExecution","id":"inspect","command":"检查","exitCode":1,"aggregatedOutput":"未通过"}}),
                                );
                            }
                        }
                        event("turn/completed", json!({"turn":{"status":"completed"}}));
                    } else if pi {
                        for body in ["开始检查", "校验完成"] {
                            emit(json!({"type":"turn_start"}));
                            emit(json!({"type":"message_start","message":{"role":"assistant"}}));
                            emit(
                                json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"待校正"}}),
                            );
                            emit(
                                json!({"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":body}}),
                            );
                            emit(
                                json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"迟到"}}),
                            );
                            emit(
                                json!({"type":"message_end","message":{"role":"assistant","content":[]}}),
                            );
                            if body == "开始检查" {
                                emit(
                                    json!({"type":"tool_execution_start","toolCallId":"inspect","toolName":"bash","args":{"command":"检查"}}),
                                );
                                emit(
                                    json!({"type":"tool_execution_end","toolCallId":"inspect","toolName":"bash","isError":true,"result":{"content":[{"type":"text","text":"未通过"}]}}),
                                );
                                emit(
                                    json!({"type":"tool_execution_start","toolCallId":"fix","toolName":"edit","args":{"path":"a.rs"}}),
                                );
                                emit(
                                    json!({"type":"tool_execution_end","toolCallId":"fix","toolName":"edit",
                                    "result":{"details":{"patch":"-old\n+new"}}}),
                                );
                                emit(
                                    json!({"type":"tool_execution_start","toolCallId":"add","toolName":"write","args":{"path":"b.rs","content":"one\ntwo"}}),
                                );
                                emit(
                                    json!({"type":"tool_execution_end","toolCallId":"add","toolName":"write","result":{}}),
                                );
                            }
                            emit(json!({"type":"turn_end"}));
                        }
                        emit(json!({"type":"agent_end"}));
                    } else {
                        for status in ["in_progress", "completed"] {
                            event(
                                "session/update",
                                json!({"sessionId":native,"update":{"sessionUpdate":"plan","entries":[{"content":"检查并验证","status":status}]}}),
                            );
                        }
                        for u in [
                            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"开始检查"}}),
                            json!({"sessionUpdate":"tool_call","toolCallId":"inspect","kind":"execute","title":"检查","rawInput":{"command":"检查"},"status":"in_progress"}),
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"inspect","status":"failed","rawOutput":{"stderr":"未通过"}}),
                            json!({"sessionUpdate":"tool_call","toolCallId":"inspect","title":"old","status":"pending","rawInput":{"command":"old"},"rawOutput":{"stdout":"old"}}),
                            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"校验完成"}}),
                        ] {
                            event("session/update", json!({"sessionId":native,"update":u}));
                        }
                        reply(json!({"stopReason":"end_turn"}));
                    }
                    continue;
                }
                if msg == "mixed" {
                    event(
                        "item/agentMessage/delta",
                        json!({"itemId":"a","delta":"先看一下代码"}),
                    );
                    event(
                        "item/started",
                        json!({"item":{"type":"commandExecution","id":"c1","command":"rg foo"}}),
                    );
                    event(
                        "item/completed",
                        json!({"item":{"type":"commandExecution","id":"c1","command":"rg foo","status":"completed","aggregatedOutput":"hit"}}),
                    );
                    event(
                        "item/agentMessage/delta",
                        json!({"itemId":"b","delta":"最终答案"}),
                    );
                    event("turn/completed", json!({"turn":{"status":"completed"}}));
                    continue;
                }
                if msg == "crash" {
                    event(
                        "item/agentMessage/delta",
                        json!({"itemId":"a","delta":"崩溃前已经输出的内容"}),
                    );
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    std::process::exit(3);
                }
                if msg == "unsupported" {
                    emit(json!({"id":920,"method":"item/tool/call","params":{"tool":"x"}}));
                    continue;
                }
                if msg == "slow-answer" {
                    std::thread::sleep(std::time::Duration::from_secs(4));
                    event(
                        "session/update",
                        json!({"sessionId":native,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"迟到"}}}),
                    );
                    reply(json!({"stopReason":"cancelled"}));
                    continue;
                }
                if msg == "blocks" {
                    let say = |t: &str| {
                        emit(
                            json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":t}}),
                        )
                    };
                    say("先看");
                    emit(
                        json!({"type":"tool_execution_start","toolCallId":"b1","toolName":"bash"}),
                    );
                    say("结论");
                    emit(json!({"type":"agent_end"}));
                    continue;
                }
                if msg == "parallel" {
                    emit(
                        json!({"id":910,"method":"item/commandExecution/requestApproval","params":{"command":"one"}}),
                    );
                    emit(
                        json!({"id":911,"method":"item/commandExecution/requestApproval","params":{"command":"two"}}),
                    );
                    continue;
                }
                if let Some(n) = msg
                    .strip_prefix("flood ")
                    .and_then(|n| n.parse::<u64>().ok())
                {
                    for i in 0..n {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                        event(
                            "item/agentMessage/delta",
                            json!({"itemId":"a","delta":format!("第{i}段流式文字内容，")}),
                        );
                    }
                    event(
                        "item/agentMessage/delta",
                        json!({"itemId":"a","delta":"FLOOD-END"}),
                    );
                    event("turn/completed", json!({"turn":{"status":"completed"}}));
                    continue;
                }
                if msg == "hold" {
                    continue;
                }
                if codex && matches!(msg, "请整理本轮修改" | "生成长回复") {
                    let short = msg == "请整理本轮修改";
                    if short {
                        let gate =
                            std::path::PathBuf::from(std::env::var_os("TEDR_RUST_HOME").unwrap())
                                .join("prompt-sampled");
                        let deadline =
                            std::time::Instant::now() + std::time::Duration::from_secs(10);
                        while !gate.exists() {
                            anyhow::ensure!(
                                std::time::Instant::now() < deadline,
                                "prompt sampling timed out"
                            );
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
            "session/cancel" if permission.is_some() => {}
            "" if id == 911 => {
                let outcome = &r["result"]["outcome"];
                let reason = if outcome == &json!({"outcome":"cancelled"}) {
                    "cancelled"
                } else {
                    anyhow::ensure!(outcome == &json!({"outcome":"selected","optionId":"no"}));
                    "end_turn"
                };
                emit(
                    json!({"jsonrpc":"2.0","id":permission.take(),"result":{"stopReason":reason}}),
                );
            }
            "" if id == 910 => {}
            "" if r.get("error").is_some() => {
                event(
                    "item/agentMessage/delta",
                    json!({"itemId":"a","delta":"已跳过不支持的请求"}),
                );
                event("turn/completed", json!({"turn":{"status":"completed"}}));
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
