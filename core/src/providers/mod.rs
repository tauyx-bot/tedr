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
pub(crate) mod orca_acp_replay;
pub(crate) mod orca_codex_helpers;
pub(crate) mod orca_codex_image;
mod orca_pi_failure;
pub(crate) mod pi;
use base64::Engine;

pub fn text(v: &V) -> &str {
    v.as_str().unwrap_or("")
}
pub fn items(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}
pub struct Agent {
    codex_activity: codex::Activity,
    pi_failure: orca_pi_failure::Failure,
    pub(crate) notice: cursor::ReplyNotice,
    pub init_us: u128,
    pub pipe: std::sync::Arc<Pipe>,
    pub kind: Provider,
    pub native: String,
    /// The Agent's own record of the session, when it told us.
    pub path: Option<std::path::PathBuf>,
    pub settings: Settings,
    pub full: bool,
    pub configs: V,
    pub turn: String,
    pub resume_method: &'static str,
}
impl Agent {
    pub async fn start(kind: &str, cwd: &Path) -> Result<(Self, crate::process::Notifications)> {
        let start = std::time::Instant::now();
        let (pipe, events) = Pipe::spawn(kind, cwd)?;
        let kind: Provider = kind.parse().map_err(|_| anyhow::anyhow!("未知 Agent"))?;
        let info = json!({"name":"tedr","version":env!("CARGO_PKG_VERSION")});
        let resume_method = match kind {
            Provider::Codex => {
                codex::initialize(&pipe, info).await?;
                ""
            }
            Provider::Pi => "",
            Provider::Cursor => cursor::initialize(&pipe, info).await?,
        };
        let init_us = start
            .elapsed()
            .as_micros()
            .saturating_sub(pipe.spawn_us.iter().sum());
        Ok((
            Self {
                pi_failure: Default::default(),
                codex_activity: Default::default(),
                notice: Default::default(),
                pipe: pipe.into(),
                init_us,
                kind,
                native: String::new(),
                path: None,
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
            Provider::Codex => self.open_codex(cwd, native).await?,
            Provider::Pi => self.open_pi(native).await?,
            Provider::Cursor => self.open_cursor(cwd, native).await?,
        }
        ensure!(
            !self.native.is_empty()
                && self.native != "current"
                && native.is_none_or(|n| n == self.native),
            "Agent 未确认会话身份"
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
    /// `stop` ends the wait for a slow first answer; the message itself stays sent.
    pub async fn prompt(
        &mut self,
        message: &str,
        files: &[String],
        id: &str,
        stop: &tokio::sync::Notify,
    ) -> Result<()> {
        self.turn = id.into();
        self.pi_failure = Default::default();
        self.notice = Default::default();
        use agent_client_protocol::v1::schema::{ContentBlock, ImageContent};
        if self.kind == Provider::Codex {
            let mut input = vec![json!({"type":"text","text":message})];
            input.extend(
                files
                    .iter()
                    .map(|path| json!({"type":"localImage","path":path})),
            );
            return self.send_codex(id, input).await;
        }
        let mut input = Vec::new();
        if self.kind == Provider::Cursor {
            input.push(ContentBlock::from(message.to_owned()));
        }
        let mut images = vec![];
        for path in files {
            let bytes = tokio::fs::read(path).await?;
            ensure!(bytes.len() <= 8 << 20, "图片过大");
            let mime = if bytes.starts_with(&[255, 216]) {
                "image/jpeg"
            } else if bytes.starts_with(b"RIFF") {
                "image/webp"
            } else {
                "image/png"
            };
            let data = base64::engine::general_purpose::STANDARD.encode(bytes);
            if self.kind == Provider::Pi {
                images.push(json!({"type":"image","mimeType":mime,"data":data}))
            } else {
                input.push(ContentBlock::Image(ImageContent::new(data, mime)))
            }
        }
        if self.kind == Provider::Pi {
            self.send_pi(message, images).await
        } else {
            self.send_cursor(id, input, stop).await
        }
    }
    pub async fn interrupt(&self) -> Result<()> {
        match self.kind {
            Provider::Codex => self.interrupt_codex().await,
            Provider::Pi => self.interrupt_pi().await,
            Provider::Cursor => self.interrupt_cursor().await,
        }
    }
}
