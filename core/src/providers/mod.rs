use crate::process::Pipe;
use anyhow::{Result, bail, ensure};
use serde_json::{Value as V, json};
use std::{path::Path, time::Duration};
use tedr_protocol::{Provider, Settings};
pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod cursor;
pub(crate) mod events;
pub(crate) mod interactions;
mod models;
pub(crate) mod orca_acp_replay;
mod orca_claude_patch;
pub(crate) mod orca_codex_helpers;
pub(crate) mod orca_codex_image;
mod orca_pi_failure;
pub(crate) mod pi;
use base64::Engine;

fn inline_image(mime: &str, data: &str, limit: usize) -> Option<String> {
    if data.is_empty()
        || data.len() > limit
        || !matches!(
            mime,
            "image/png" | "image/jpeg" | "image/webp" | "image/gif"
        )
    {
        return None;
    }
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    Some(format!("data:{mime};base64,{data}"))
}

pub fn text(v: &V) -> &str {
    v.as_str().unwrap_or("")
}
pub fn items(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}
pub struct Agent {
    claude_blocks: claude::Blocks,
    codex_activity: codex::Activity,
    pi_failure: orca_pi_failure::Failure,
    cursor_activity: cursor::Activity,
    pub init_us: u128,
    pub pipe: std::sync::Arc<Pipe>,
    pub kind: Provider,
    pub native: String,
    /// The Agent's own record of the session, when it told us.
    pub path: Option<std::path::PathBuf>,
    pub settings: Settings,
    pub full: bool,
    configs: Option<cursor::Config>,
    pub turn: String,
    pub resume_method: &'static str,
}
impl Agent {
    pub async fn start(kind: &str, cwd: &Path) -> Result<(Self, crate::process::Notifications)> {
        Self::start_session(kind, cwd, None).await
    }
    pub async fn start_session(
        kind: &str,
        cwd: &Path,
        native: Option<&str>,
    ) -> Result<(Self, crate::process::Notifications)> {
        let start = std::time::Instant::now();
        #[cfg(all(feature = "isolated-history", not(feature = "automation")))]
        if let Ok(allowed) = std::env::var("TEDR_REAL_AGENT") {
            ensure!(kind == allowed, "隔离测试未授权此 Agent");
        }
        let mut session = String::new();
        let (pipe, events) = if kind == "claude" {
            let (cmd, id) = claude::launch(native)?;
            session = id;
            Pipe::launch(kind, cwd, cmd)?
        } else {
            Pipe::spawn(kind, cwd)?
        };
        let kind: Provider = kind.parse().map_err(|_| anyhow::anyhow!("未知 Agent"))?;
        let info = json!({"name":"tedr","version":env!("CARGO_PKG_VERSION")});
        let handshake = async {
            Ok::<_, anyhow::Error>(match kind {
                Provider::Codex => {
                    codex::initialize(&pipe, info).await?;
                    ""
                }
                Provider::Pi => "",
                Provider::Claude => {
                    let init = pipe.call("claude:initialize", json!({})).await?;
                    ensure!(init.is_object(), "Claude 初始化失败");
                    let _ = pipe.claude_models.set(claude::models(&init));
                    ""
                }
                Provider::Cursor => cursor::initialize(&pipe, info).await?,
            })
        };
        let resume_method = handshake.await.map_err(|e| {
            if matches!(
                crate::error::AgentError::of(&e),
                Some(crate::error::AgentError::Timeout)
            ) {
                crate::error::AgentError::HandshakeTimeout.into()
            } else {
                e
            }
        })?;
        let init_us = start
            .elapsed()
            .as_micros()
            .saturating_sub(pipe.spawn_us.iter().sum());
        Ok((
            Self {
                claude_blocks: Default::default(),
                pi_failure: Default::default(),
                codex_activity: Default::default(),
                cursor_activity: Default::default(),
                pipe: pipe.into(),
                init_us,
                kind,
                native: session,
                path: None,
                settings: Settings::default(),
                full: false,
                configs: None,
                turn: String::new(),
                resume_method,
            },
            events,
        ))
    }
    pub async fn open(&mut self, cwd: &Path, native: Option<&str>) -> Result<()> {
        match self.kind {
            Provider::Codex => self.open_codex(cwd, native).await?,
            Provider::Pi => self.open_pi(native).await?,
            Provider::Claude => (),
            Provider::Cursor => self.open_cursor(cwd, native).await?,
        }
        ensure!(
            !self.native.is_empty()
                && self.native != "current"
                && native.is_none_or(|n| n == self.native),
            crate::error::AgentError::Identity
        );
        Ok(())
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
            Provider::Codex => self.configure_codex(field, value).await?,
            Provider::Pi => return self.configure_pi(field, value).await,
            Provider::Claude => return self.configure_claude(field, value).await,
            Provider::Cursor => return self.configure_cursor(field, value).await,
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
    pub(crate) fn requires_echo(&self) -> bool {
        self.kind == Provider::Claude
    }
    pub fn can_steer(&self) -> bool {
        matches!(self.kind, Provider::Codex | Provider::Pi) && !self.turn.is_empty()
    }
    /// `stop` ends the wait for a slow first answer; the message itself stays sent.
    pub async fn prompt(
        &mut self,
        message: &str,
        files: &[String],
        id: &str,
        stop: &tokio::sync::Notify,
        steer: bool,
    ) -> Result<(Vec<String>, bool)> {
        use agent_client_protocol::v1::schema::{ContentBlock, ImageContent};
        use base64::engine::general_purpose::STANDARD;
        ensure!(files.len() <= 10, "附件过多");
        let mut saved = Vec::with_capacity(files.len());
        let mut size = message.len();
        let mut input = Vec::new();
        let mut acp = Vec::new();
        match self.kind {
            Provider::Codex | Provider::Claude => input.push(json!({"type":"text","text":message})),
            Provider::Cursor => acp.push(ContentBlock::from(message.to_owned())),
            Provider::Pi => {}
        }
        for path in files {
            let inline = path.strip_prefix("data:");
            let bytes = if let Some(uri) = inline {
                let (_, data) = uri
                    .split_once(";base64,")
                    .ok_or_else(|| anyhow::anyhow!("图片格式无效"))?;
                ensure!(data.len() <= 12 << 20, "图片过大");
                STANDARD
                    .decode(data)
                    .map_err(|_| anyhow::anyhow!("图片不可用"))?
            } else {
                let meta = tokio::fs::metadata(path).await?;
                ensure!(
                    meta.is_file() && meta.len() <= 8 << 20,
                    "附件不可用或图片过大"
                );
                tokio::fs::read(path).await?
            };
            ensure!(bytes.len() <= 8 << 20, "图片过大");
            let mime = match bytes.as_slice() {
                [255, 216, ..] => "image/jpeg",
                [137, 80, 78, 71, 13, 10, 26, 10, ..] => "image/png",
                [b'G', b'I', b'F', b'8', ..] => "image/gif",
                [
                    b'R',
                    b'I',
                    b'F',
                    b'F',
                    _,
                    _,
                    _,
                    _,
                    b'W',
                    b'E',
                    b'B',
                    b'P',
                    ..,
                ] => "image/webp",
                _ => bail!("图片格式无效"),
            };
            let mut image = format!("data:{mime};base64,");
            let offset = image.len();
            if inline.is_some() {
                ensure!(path.starts_with(&image), "图片格式不匹配");
                image.push_str(&path[offset..]);
            } else {
                STANDARD.encode_string(bytes, &mut image);
            }
            size += image.len();
            ensure!(size <= 15 << 20, "消息和图片超出传输限制");
            let data = &image[offset..];
            match self.kind {
                Provider::Codex if inline.is_some() => {
                    input.push(json!({"type":"image","url":path}))
                }
                Provider::Codex => input.push(json!({"type":"localImage","path":path})),
                Provider::Pi => input.push(json!({"type":"image","mimeType":mime,"data":data})),
                Provider::Claude => input.push(json!({"type":"image","source":{"type":"base64","media_type":mime,"data":data}})),
                Provider::Cursor => acp.push(ContentBlock::Image(ImageContent::new(data, mime))),
            }
            saved.push(image);
        }
        if !steer {
            if self.kind == Provider::Claude {
                self.claude_blocks.next_turn();
            }
            self.turn = id.into();
            self.pi_failure = Default::default();
        }
        match self.kind {
            Provider::Codex if steer => self.steer_codex(id, input).await?,
            Provider::Codex => self.send_codex(id, input).await?,
            Provider::Pi => return Ok((saved, self.send_pi(message, input, steer).await?)),
            Provider::Claude | Provider::Cursor if steer => bail!("当前会话不支持追加"),
            Provider::Claude => self.pipe.write(json!({"type":"user","session_id":self.native,"uuid":id,"parent_tool_use_id":null,"message":{"role":"user","content":input}})).await?,
            Provider::Cursor => self.send_cursor(id, acp, stop).await?,
        }
        Ok((saved, false))
    }
    pub async fn interrupt(&self) -> Result<()> {
        match self.kind {
            Provider::Codex => self.interrupt_codex().await,
            Provider::Pi => self.interrupt_pi().await,
            Provider::Claude => self
                .pipe
                .call("claude:interrupt", json!({}))
                .await
                .map(drop),
            Provider::Cursor => self.interrupt_cursor().await,
        }
    }
}
