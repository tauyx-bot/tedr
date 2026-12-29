use super::*;
#[derive(Default)]
pub(super) struct Claude {
    held: Option<V>,
    mode: String,
}
impl Claude {
    pub(super) fn handle(&mut self, r: &V) -> Result<bool> {
        match text(&r["type"]) {
            "control_request" => {
                if r["request"]["subtype"] == "fixture_reverse" {
                    let response = json!({"type":"control_response","response":{"subtype":"success","request_id":r["request_id"],"response":r["request"]["tag"]}});
                    if let Some(first) = self.held.take() {
                        emit(response);
                        emit(first);
                    } else {
                        self.held = Some(response);
                        emit(json!({"type":"system","subtype":"status"}));
                        emit(
                            json!({"type":"control_request","request_id":"early","request":{"subtype":"can_use_tool","tool_name":"Read","tool_use_id":"r","input":{"file_path":"fixture.txt"}}}),
                        );
                    }
                    return Ok(true);
                }
                let data = match text(&r["request"]["subtype"]) {
                    "set_permission_mode" => {
                        self.mode = text(&r["request"]["mode"]).into();
                        json!({})
                    }
                    "get_settings" => json!({"applied":{"model":"mock/claude","effort":null}}),
                    "initialize" => {
                        json!({"models":[{"value":"mock/claude","displayName":"Mock Claude"}],"current_permission_mode":"manual"})
                    }
                    _ => json!({}),
                };
                emit(
                    json!({"type":"control_response","response":{"subtype":"success","request_id":r["request_id"],"response":data}}),
                );
                if r["request"]["subtype"] == "interrupt" {
                    let session = std::env::var("TEDR_MOCK_SESSION")?;
                    emit(
                        json!({"type":"user","session_id":session,"uuid":"stop","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}),
                    );
                    emit(
                        json!({"type":"result","session_id":session,"subtype":"error_during_execution","terminal_reason":"aborted_streaming","is_error":true}),
                    );
                }
            }
            "control_response" if std::env::var_os("TEDR_MOCK_SESSION").is_some() => {
                let response = &r["response"];
                let decision = text(&response["response"]["behavior"]);
                if response["request_id"] == "plan" {
                    if decision == "allow" {
                        assert_eq!(self.mode, "manual");
                        emit(
                            json!({"type":"control_request","request_id":"edit","request":{"subtype":"can_use_tool","tool_name":"Edit","tool_use_id":"edit1","input":{"file_path":"file.txt","old_string":"old","new_string":"new"}}}),
                        );
                    } else {
                        assert_eq!(decision, "deny");
                        assert_eq!(self.mode, "plan");
                        emit(json!({"type":"result","subtype":"success"}));
                    }
                    return Ok(true);
                }
                if response["request_id"] == "edit" {
                    assert_eq!(decision, "deny");
                    emit(json!({"type":"result","subtype":"success"}));
                    return Ok(true);
                }
                assert_eq!(
                    *r,
                    json!({"type":"control_response","response":{"request_id":"form","subtype":"success","response":{"action":"accept","content":{"count":3}}}})
                );
                let session = std::env::var("TEDR_MOCK_SESSION")?;
                emit(
                    json!({"type":"assistant","session_id":session,"message":{"id":"accepted","content":[{"type":"text","text":"typed form received"}]}}),
                );
                emit(json!({"type":"result","session_id":session,"subtype":"success"}));
            }
            "user" if std::env::var_os("TEDR_MOCK_SESSION").is_some() => {
                let session = std::env::var("TEDR_MOCK_SESSION")?;
                assert_eq!(r["session_id"], session);
                if r["message"]["content"][0]["text"] == "disconnect-before-ack" {
                    return Ok(false);
                }
                emit(r.clone());
                if r["message"]["content"][0]["text"] == "review-plan" {
                    assert_eq!(self.mode, "plan");
                    emit(
                        json!({"type":"control_request","request_id":"plan","request":{"subtype":"can_use_tool","tool_name":"ExitPlanMode","tool_use_id":"plan1","input":{"plan":"检查代码"}}}),
                    );
                    return Ok(true);
                }
                if r["message"]["content"][0]["text"] == "turn-contract" {
                    for (id, cmd, output, failed) in [
                        ("inspect", "检查", "未通过", true),
                        ("verify", "复查", "已通过", false),
                    ] {
                        let mut blocks = vec![
                            json!({"type":"tool_use","id":id,"name":"Bash","input":{"command":cmd}}),
                        ];
                        if failed {
                            blocks.insert(0, json!({"type":"text","text":"开始检查"}));
                        }
                        emit(
                            json!({"type":"assistant","session_id":session,"message":{"id":if failed{"first"}else{"retry"},"content":blocks}}),
                        );
                        emit(
                            json!({"type":"user","session_id":session,"message":{"content":[{"type":"tool_result","tool_use_id":id,"is_error":failed,"content":output}]}}),
                        );
                    }
                    emit(
                        json!({"type":"assistant","session_id":session,"message":{"id":"last","content":[{"type":"text","text":"校验完成"}]}}),
                    );
                    emit(json!({"type":"result","session_id":session,"subtype":"success"}));
                    return Ok(true);
                }
                let prompt = text(&r["message"]["content"][0]["text"]);
                if matches!(prompt, "interrupt-me" | "crash") {
                    emit(
                        json!({"type":"stream_event","session_id":session,"event":{"type":"message_start","message":{"id":"partial"}}}),
                    );
                    emit(
                        json!({"type":"stream_event","session_id":session,"event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":if prompt=="crash"{"崩溃前已经输出的内容"}else{"partial reply"}}}}),
                    );
                    if prompt == "crash" {
                        return Ok(false);
                    }
                    return Ok(true);
                }
                if r["message"]["content"][0]["text"] == "mcp-form" {
                    emit(
                        json!({"type":"control_request","request_id":"form","request":{"subtype":"elicitation","mcp_server_name":"demo","message":"数量","requested_schema":{"type":"object","properties":{"count":{"type":"integer"}},"required":["count"]}}}),
                    );
                    return Ok(true);
                }
                if r["message"]["content"][0]["text"] == "parallel-tools" {
                    for event in [
                        json!({"type":"message_start","message":{"id":"tools"}}),
                        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"检查文件"}}),
                        json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"first","name":"Read","input":{}}}),
                        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":"}}),
                        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"a.txt\"}"}}),
                        json!({"type":"content_block_stop","index":1}),
                    ] {
                        emit(json!({"type":"stream_event","session_id":session,"event":event}));
                    }
                    emit(
                        json!({"type":"assistant","session_id":session,"message":{"id":"tools","content":[
                            {"type":"text","text":"检查文件"},
                            {"type":"tool_use","id":"first","name":"Read","input":{"file_path":"a.txt"}},
                            {"type":"tool_use","id":"second","name":"Read","input":{"file_path":"b.txt"}}
                        ]}}),
                    );
                    emit(
                        json!({"type":"user","session_id":session,"message":{"role":"user","content":[
                            {"type":"tool_result","tool_use_id":"second","is_error":true,"content":"missing"},
                            {"type":"tool_result","tool_use_id":"first","content":[{"type":"text","text":"found"}]}
                        ]}}),
                    );
                }
                for event in [
                    json!({"type":"message_start","message":{"id":"m"}}),
                    json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Mock"}}),
                ] {
                    emit(json!({"type":"stream_event","session_id":session,"event":event}));
                }
                let answer = if prompt == "之后" {
                    "模拟回复 42：之后"
                } else {
                    "Mock answer"
                };
                emit(
                    json!({"type":"assistant","session_id":session,"message":{"id":"m","content":[{"type":"text","text":answer}]}}),
                );
                emit(
                    json!({"type":"result","session_id":session,"subtype":"success","result":answer}),
                );
            }
            _ => anyhow::bail!("unexpected mock Claude frame"),
        }
        Ok(true)
    }
}
