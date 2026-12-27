use crate::process::Pipe;
use anyhow::{Result, bail, ensure};
use serde_json::{Value as V, json};
use std::{path::Path, time::Duration};
use tedr_protocol::{Provider, Settings};
mod codex;
pub(crate) mod cursor;
pub(crate) mod events;
pub(crate) mod interactions;
mod models;
mod pi;
use base64::Engine;
use tokio::sync::mpsc;

pub fn text(v: &V) -> &str {
    v.as_str().unwrap_or("")
}
pub fn items(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}
pub struct Agent {
    pub init_us: u128,
    pub pipe: std::sync::Arc<Pipe>,
    pub kind: Provider,
    pub native: String,
    pub settings: Settings,
    pub full: bool,
    pub configs: V,
    pub turn: String,
    pub resume_method: &'static str,
}
impl Agent {
    pub async fn start(kind: &str, cwd: &Path) -> Result<(Self, mpsc::Receiver<V>)> {
        let start = std::time::Instant::now();
        let (pipe, events) = Pipe::spawn(kind, cwd)?;
        let mut resume_method = "session/load";
        if kind != "pi" {
            let info = json!({"name":"tedr","version":env!("CARGO_PKG_VERSION")});
            let params = if kind == "codex" {
                json!({"clientInfo":info,"capabilities":{"experimentalApi":true}})
            } else {
                json!({"protocolVersion":1,"clientInfo":info,"clientCapabilities":{"_meta":{"parameterizedModelPicker":true},"terminal":false}})
            };
            let init = pipe.call("initialize", params).await?;
            if kind == "codex" {
                pipe.write(json!({"jsonrpc":"2.0","method":"initialized"}))
                    .await?;
            } else if init["agentCapabilities"]["loadSession"] != true
                && !init["agentCapabilities"]["sessionCapabilities"]["resume"].is_null()
            {
                resume_method = "session/resume";
            }
        }
        let init_us = start
            .elapsed()
            .as_micros()
            .saturating_sub(pipe.spawn_us.iter().sum());
        Ok((
            Self {
                pipe: pipe.into(),
                init_us,
                kind: kind.parse().map_err(|_| anyhow::anyhow!("未知 Agent"))?,
                native: String::new(),
                settings: Settings::default(),
                full: false,
                configs: V::Null,
                turn: String::new(),
                resume_method,
            },
            events,
        ))
    }
    pub async fn open(&mut self, cwd: &Path, native: Option<&str>) -> Result<()> {
        match self.kind {
            Provider::Codex => {
                let result = if let Some(id) = native {
                    let params = json!({"cwd":cwd,"threadId":id,"excludeTurns":true});
                    match self.pipe.call("thread/resume", params.clone()).await {
                        Err(e)
                            if ["is closing", "already has an active writer"].iter().any(
                                |reason| e.to_string().contains(&format!("thread {id} {reason}")),
                            ) =>
                        {
                            tokio::time::sleep(Duration::from_millis(150)).await;
                            self.pipe.call("thread/resume", params).await?
                        }
                        r => r?,
                    }
                } else {
                    self.pipe.call("thread/start",json!({"cwd":cwd,"sandbox":"danger-full-access","approvalPolicy":"never"})).await?
                };
                self.native = text(&result["thread"]["id"]).into();
                self.settings = Settings {
                    model: result["model"].as_str().map(str::to_owned),
                    thinking: result["reasoningEffort"].as_str().map(str::to_owned),
                    permission: result["collaborationMode"]["mode"]
                        .as_str()
                        .map(str::to_owned),
                    ..Default::default()
                };
                self.full = native.is_none()
                    && result["sandbox"]["type"] == "dangerFullAccess"
                    && result["approvalPolicy"] == "never";
            }
            Provider::Pi => {
                let result = if let Some(id) = native {
                    self.pipe
                        .call("pi:switch_session", json!({"sessionPath":id}))
                        .await?
                } else {
                    self.pipe.call("pi:new_session", json!({})).await?
                };
                ensure!(result["cancelled"] != true, "Pi 取消切换");
                self.pi_state().await?;
            }
            _ => {
                let mut params = json!({"cwd":cwd,"mcpServers":[]});
                if let Some(id) = native {
                    params["sessionId"] = json!(id);
                }
                let v = self
                    .pipe
                    .call(
                        if native.is_some() {
                            self.resume_method
                        } else {
                            "session/new"
                        },
                        params,
                    )
                    .await?;
                self.native = v["sessionId"]
                    .as_str()
                    .or(native)
                    .unwrap_or_default()
                    .into();
                self.settings.model = v["models"]["currentModelId"].as_str().map(str::to_owned);
                self.config(&v["configOptions"]);
            }
        }
        ensure!(
            !self.native.is_empty()
                && self.native != "current"
                && native.is_none_or(|n| n == self.native),
            "Agent 未确认会话身份"
        );
        Ok(())
    }
    async fn pi_state(&mut self) -> Result<()> {
        let v = self.pipe.call("pi:get_state", json!({})).await?;
        let path = text(&v["sessionFile"]);
        ensure!(
            self.native.is_empty() || self.native == path,
            "Pi 会话已改变"
        );
        self.native = path.into();
        let model = &v["model"];
        self.settings.model = model["id"]
            .as_str()
            .zip(model["provider"].as_str())
            .map(|(id, p)| format!("{p}/{id}"));
        self.settings.thinking = v["thinkingLevel"].as_str().map(str::to_owned);
        Ok(())
    }
    pub fn config(&mut self, options: &V) {
        if !options.is_array() {
            return;
        }
        self.configs = options.clone();
        for option in items(options) {
            match text(&option["category"]) {
                "model" => self.settings.model = option["currentValue"].as_str().map(str::to_owned),
                "thought_level" => {
                    self.settings.thinking = option["currentValue"].as_str().map(str::to_owned)
                }
                _ => {}
            }
        }
    }
    pub async fn set(&mut self, op: &str, value: &str) -> Result<()> {
        let field = match op {
            "set_model" => "model",
            "set_thinking" => "thinking",
            "set_permission_mode" => "permission",
            _ => bail!("未知设置"),
        };
        ensure!(!value.is_empty(), "空配置");
        match self.kind {
            Provider::Codex => {
                let mut v = json!({"threadId":self.native});
                match field {
                    "model" => v["model"] = json!(value),
                    "thinking" => v["effort"] = json!(value),
                    _ => {
                        ensure!(
                            matches!(value, "plan" | "default") && self.settings.model.is_some(),
                            "无法切换计划模式"
                        );
                        v["collaborationMode"] = json!({"mode":value,"settings":{"model":self.settings.model,"reasoning_effort":self.settings.thinking,"developer_instructions":null}});
                    }
                }
                self.pipe.call("thread/settings/update", v).await?;
            }
            Provider::Pi => {
                if field == "model" {
                    let (provider, id) = value
                        .split_once('/')
                        .ok_or_else(|| anyhow::anyhow!("Pi 需要 provider/modelId"))?;
                    self.pipe
                        .call("pi:set_model", json!({"provider":provider,"modelId":id}))
                        .await?;
                } else {
                    ensure!(field == "thinking");
                    self.pipe
                        .call("pi:set_thinking_level", json!({"level":value}))
                        .await?;
                }
                self.pi_state().await?;
                ensure!(
                    (if field == "model" {
                        &self.settings.model
                    } else {
                        &self.settings.thinking
                    })
                    .as_deref()
                        == Some(value),
                    "Pi 未确认设置"
                );
                return Ok(());
            }
            _ => {
                ensure!(field != "permission");
                let category = if field == "model" {
                    "model"
                } else {
                    "thought_level"
                };
                if let Some(o) = items(&self.configs)
                    .iter()
                    .find(|o| o["category"] == category || o["id"] == category)
                {
                    let v = self
                        .pipe
                        .call(
                            "session/set_config_option",
                            json!({"sessionId":self.native,"configId":o["id"],"value":value}),
                        )
                        .await?;
                    self.config(&v["configOptions"]);
                    ensure!(
                        (if field == "model" {
                            &self.settings.model
                        } else {
                            &self.settings.thinking
                        })
                        .as_deref()
                            == Some(value),
                        "Cursor 未确认设置"
                    );
                    return Ok(());
                }
                ensure!(field == "model", "Cursor 未提供该选项");
                self.pipe
                    .call(
                        "session/set_model",
                        json!({"sessionId":self.native,"modelId":value}),
                    )
                    .await?;
            }
        }
        if field == "model" && self.settings.model.as_deref() != Some(value) {
            self.settings.thinking = None;
        }
        match field {
            "model" => self.settings.model = Some(value.into()),
            "thinking" => self.settings.thinking = Some(value.into()),
            _ => self.settings.permission = Some(value.into()),
        };
        Ok(())
    }
    pub async fn prompt(&mut self, message: &str, files: &[String], id: &str) -> Result<()> {
        self.turn = id.into();
        let mut input = vec![json!({"type":"text","text":message})];
        let mut images = vec![];
        for path in files {
            if self.kind == Provider::Codex {
                input.push(json!({"type":"localImage","path":path}));
                continue;
            }
            let bytes = tokio::fs::read(path).await?;
            ensure!(bytes.len() <= 8 << 20, "图片过大");
            let mime = if bytes.starts_with(&[255, 216]) {
                "image/jpeg"
            } else if bytes.starts_with(b"RIFF") {
                "image/webp"
            } else {
                "image/png"
            };
            let image = json!({"type":"image","mimeType":mime,"data":base64::engine::general_purpose::STANDARD.encode(bytes)});
            if self.kind == Provider::Pi {
                images.push(image)
            } else {
                input.push(image)
            }
        }
        match self.kind {
            Provider::Codex => {
                if !self.full {
                    self.pipe.call("thread/settings/update",json!({"threadId":self.native,"approvalPolicy":"never","sandboxPolicy":{"type":"dangerFullAccess"}})).await?;
                    self.full = true;
                }
                let v = self
                    .pipe
                    .call(
                        "turn/start",
                        json!({"threadId":self.native,"clientUserMessageId":id,"input":input}),
                    )
                    .await?;
                self.turn = text(&v["turn"]["id"]).into();
            }
            Provider::Pi => {
                self.pipe
                    .call("pi:prompt", json!({"message":message,"images":images}))
                    .await?;
            }
            _ => {
                self.pipe
                    .acceptance
                    .prompt(&self.pipe, &self.native, id, input)
                    .await?
            }
        }
        Ok(())
    }
    pub async fn interrupt(&self) -> Result<()> {
        match self.kind{Provider::Codex=>{self.pipe.call("turn/interrupt",json!({"threadId":self.native,"turnId":self.turn})).await?;},
            Provider::Pi=>{self.pipe.call("pi:abort",json!({})).await?;},
            _=>self.pipe.write(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.native}})).await?}
        Ok(())
    }
}
