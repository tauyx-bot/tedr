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
use base64::{Engine, engine::general_purpose::STANDARD};

use tedr_protocol::inline_image::supported as supported_image;

const MAX_ATTACHMENT: usize = 8 << 20;

async fn read_attachment(path: &Path) -> Result<Vec<u8>> {
    let meta = tokio::fs::metadata(path).await?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_ATTACHMENT as u64,
        "附件不可用或图片过大"
    );
    bounded_attachment(tokio::fs::File::open(path).await?, meta.len() as usize).await
}

async fn bounded_attachment(
    reader: impl tokio::io::AsyncRead + Unpin,
    hint: usize,
) -> Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let mut bytes = Vec::with_capacity(hint);
    reader
        .take(MAX_ATTACHMENT as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(bytes.len() <= MAX_ATTACHMENT, "图片过大");
    Ok(bytes)
}

#[tokio::test]
async fn growing_attachment_stops_at_first_excess_byte() -> Result<()> {
    let bytes = vec![0; MAX_ATTACHMENT + 2];
    assert_eq!(
        bounded_attachment(&bytes[..MAX_ATTACHMENT], 1).await?.len(),
        MAX_ATTACHMENT
    );
    let mut input = bytes.as_slice();
    assert!(bounded_attachment(&mut input, 1).await.is_err());
    assert_eq!(input.len(), 1);
    Ok(())
}

fn encode_attachment(bytes: &[u8], image: &mut String, remaining: usize) -> Result<()> {
    let len = base64::encoded_len(bytes.len(), true).ok_or_else(|| anyhow::anyhow!("图片过大"))?;
    ensure!(image.len() + len <= remaining, "消息和图片超出传输限制");
    image.reserve_exact(len);
    STANDARD.encode_string(bytes, image);
    Ok(())
}

#[test]
fn attachment_budget_includes_prefix_and_padding() -> Result<()> {
    for len in 1..=6 {
        let bytes = vec![42; len];
        let mut image = String::from("data:image/png;base64,");
        let expected = format!("{image}{}", STANDARD.encode(&bytes));
        assert!(encode_attachment(&bytes, &mut image, expected.len() - 1).is_err());
        assert_eq!(image, "data:image/png;base64,");
        encode_attachment(&bytes, &mut image, expected.len())?;
        assert_eq!(image, expected);
    }
    Ok(())
}

fn attachment_mime(bytes: &[u8]) -> Option<&'static str> {
    let mime = image::guess_format(bytes).ok()?.to_mime_type();
    supported_image(mime).then_some(mime)
}

#[test]
fn attachment_headers_reject_partial_and_unsupported_formats() {
    assert_eq!(attachment_mime(b"GIF89a"), Some("image/gif"));
    assert_eq!(attachment_mime(b"GIF87a"), Some("image/gif"));
    assert_eq!(attachment_mime(b"\xff\xd8\xff"), Some("image/jpeg"));
    assert_eq!(attachment_mime(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
    assert_eq!(attachment_mime(b"RIFF1234WEBP"), Some("image/webp"));
    for bytes in [b"GIF8".as_slice(), b"\xff\xd8", b"BM", b"RIFF1234WAVE"] {
        assert_eq!(attachment_mime(bytes), None);
    }
}

fn inline_image(mime: &str, data: &str, limit: usize) -> Option<String> {
    if data.is_empty() || data.len() > limit || !supported_image(mime) {
        return None;
    }
    let mut reader = base64::read::DecoderReader::new(data.as_bytes(), &STANDARD);
    std::io::copy(&mut reader, &mut std::io::sink()).ok()?;
    Some(format!("data:{mime};base64,{data}"))
}

#[test]
fn streamed_image_validation_matches_standard_base64() {
    for len in [1, 2, 3, 767, 768, 769, 8191, 8192, 8193] {
        let encoded = STANDARD.encode(vec![0xff; len]);
        let check = |data: &str| {
            let actual = inline_image("image/png", data, data.len());
            assert_eq!(actual.is_some(), STANDARD.decode(data).is_ok(), "len={len}");
        };
        check(&encoded);
        check(&encoded[..encoded.len() - 1]);
        check(&format!("{encoded}AAAA"));
        check(&format!("{encoded}!"));
        assert!(inline_image("image/png", &encoded, encoded.len() - 1).is_none());
    }
    assert!(inline_image("image/png", "AB==", 4).is_none());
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
        ensure!(files.len() <= 10, "附件过多");
        let mut saved = Vec::with_capacity(files.len());
        let mut remaining = (15usize << 20).saturating_sub(message.len());
        let mut input = Vec::new();
        let mut acp = Vec::new();
        match self.kind {
            Provider::Codex | Provider::Claude => input.push(json!({"type":"text","text":message})),
            Provider::Cursor => acp.push(ContentBlock::from(message.to_owned())),
            Provider::Pi => {}
        }
        for path in files {
            let inline = path.starts_with("data:");
            let bytes = if inline {
                let (_, data) = tedr_protocol::inline_image::parts(path)
                    .ok_or_else(|| anyhow::anyhow!("图片格式无效"))?;
                ensure!(data.len() <= 12 << 20, "图片过大");
                ensure!(path.len() <= remaining, "消息和图片超出传输限制");
                let bytes = STANDARD
                    .decode(data)
                    .map_err(|_| anyhow::anyhow!("图片不可用"))?;
                ensure!(bytes.len() <= MAX_ATTACHMENT, "图片过大");
                bytes
            } else {
                read_attachment(Path::new(path)).await?
            };
            let mime = attachment_mime(&bytes).ok_or_else(|| anyhow::anyhow!("图片格式无效"))?;
            let mut image = format!("data:{mime};base64,");
            let offset = image.len();
            if inline {
                ensure!(path.starts_with(&image), "图片格式不匹配");
                image.push_str(&path[offset..]);
            } else {
                encode_attachment(&bytes, &mut image, remaining)?;
            }
            remaining -= image.len();
            let data = &image[offset..];
            match self.kind {
                Provider::Codex if inline => {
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
