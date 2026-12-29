use crate::error::AgentError;
use crate::platform::{ExecGroup, exec_group};
use anyhow::{Result, ensure};
use serde_json::{Value as V, json};
use std::{
    collections::HashMap,
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncWriteExt,
    process::{ChildStdin, ChildStdout},
    sync::{mpsc, oneshot},
    time::timeout,
};

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<V>>>>;

// Pipe issues positive sequence numbers. Pi echoes their decimal representation.
pub(crate) fn response_id(id: &V) -> Option<u64> {
    id.as_u64().or_else(|| {
        let s = id.as_str()?;
        matches!(s.as_bytes().first(), Some(b'1'..=b'9')).then(|| s.parse().ok())?
    })
}
pub enum Incoming {
    Notification(V, Option<tokio::sync::OwnedSemaphorePermit>),
    Overflow,
    Idle(u64, Result<bool>),
}
pub type Notifications = mpsc::Receiver<Incoming>;

fn try_notify(
    tx: &mpsc::Sender<Incoming>,
    budget: &Arc<tokio::sync::Semaphore>,
    v: V,
    size: usize,
) -> bool {
    let Ok(permit) = budget.clone().try_acquire_many_owned(size as u32) else {
        return false;
    };
    tx.try_send(Incoming::Notification(v, Some(permit))).is_ok()
}

#[test]
fn pending_notifications_release_both_limits() {
    let (tx, mut rx) = mpsc::channel(1);
    let budget = Arc::new(tokio::sync::Semaphore::new(4));
    assert!(!try_notify(&tx, &budget, V::Null, 5));
    assert!(try_notify(&tx, &budget, json!(1), 2));
    assert!(!try_notify(&tx, &budget, json!(2), 1));
    assert_eq!(budget.available_permits(), 2);
    let first = rx.try_recv().unwrap();
    assert!(!try_notify(&tx, &budget, json!(3), 3));
    drop(first);
    assert!(try_notify(&tx, &budget, json!(4), 4));
}

pub struct Pipe {
    pub(crate) claude_models: std::sync::OnceLock<Vec<tedr_protocol::Model>>,
    pub(crate) notifications: mpsc::WeakSender<Incoming>,
    replay: Option<Arc<Mutex<crate::providers::orca_acp_replay::Replay>>>,
    pub(crate) acceptance: crate::providers::cursor::Acceptance,
    input: tokio::sync::Mutex<Option<ChildStdin>>,
    group: ExecGroup,
    pending: Pending,
    seq: AtomicU64,
    pub spawn_us: [u128; 3],
}

fn program(agent: &str) -> Result<Command> {
    ensure!(matches!(agent, "codex" | "pi" | "cursor"), "不支持的 Agent");
    #[cfg(feature = "automation")]
    {
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.args(["--mock", agent]);
        Ok(cmd)
    }
    #[cfg(not(feature = "automation"))]
    {
        let (bin, args): (&str, &[&str]) = match agent {
            "codex" => ("codex", &["app-server"]),
            "pi" => ("pi", &["--mode", "rpc"]),
            _ => (
                "cursor-agent",
                &["--trust", "--force", "--disable-auto-update", "acp"],
            ),
        };
        let paths = std::env::var_os("PATH").unwrap_or_default();
        let extensions: &[&str] = if cfg!(windows) {
            &[".exe", ".cmd", ".bat"]
        } else {
            &[""]
        };
        let file = std::env::split_paths(&paths)
            .filter(|p| p.is_absolute())
            .flat_map(|dir| {
                extensions
                    .iter()
                    .map(move |ext| dir.join(format!("{bin}{ext}")))
            })
            .find(|p| p.is_file())
            .or_else(|| {
                if !cfg!(windows) || bin != "cursor-agent" {
                    return None;
                }
                let path = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
                    .join("cursor-agent")
                    .join("cursor-agent.cmd");
                (path.is_absolute() && path.is_file()).then_some(path)
            })
            .ok_or_else(|| anyhow::anyhow!("未找到 {bin}"))?;
        #[cfg(windows)]
        if bin == "cursor-agent"
            && file.ends_with("cursor-agent.cmd")
            && let Some(mut cmd) = cursor_bundle(&file)
        {
            cmd.args(args);
            return Ok(cmd);
        }
        let mut cmd = Command::new(file);
        cmd.args(args);
        Ok(cmd)
    }
}
// Match the official Windows launcher without routing JSONL through PowerShell.
#[cfg(all(windows, not(feature = "automation")))]
fn cursor_bundle(launcher: &Path) -> Option<Command> {
    let root = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("cursor-agent");
    if launcher.parent()? != root {
        return None;
    }
    let (_, dir) = std::fs::read_dir(root.join("versions"))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let (stamp, hash) = name.rsplit_once('-')?;
            if hash.is_empty() || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let parts = stamp
                .split(['.', '-'])
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            let dir = entry.path();
            (matches!(parts.len(), 3 | 6)
                && dir.join("node.exe").is_file()
                && dir.join("index.js").is_file())
            .then_some((parts, dir))
        })
        .max()?;
    let mut cmd = Command::new(dir.join("node.exe"));
    cmd.arg(dir.join("index.js"))
        .env("CURSOR_INVOKED_AS", "cursor-agent.cmd");
    Some(cmd)
}

impl Pipe {
    #[cfg(feature = "automation")]
    pub fn mock_claude(cwd: &Path, executable: &str) -> Result<(Self, Notifications)> {
        let mut cmd = Command::new(executable);
        cmd.args(["--mock", "claude"]).env("TEDR_RUST_HOME", cwd);
        Self::launch("claude", cwd, cmd)
    }
    pub fn spawn(agent: &str, cwd: &Path) -> Result<(Self, Notifications)> {
        Self::launch(agent, cwd, program(agent)?)
    }
    pub(crate) fn launch(
        agent: &str,
        cwd: &Path,
        mut cmd: Command,
    ) -> Result<(Self, Notifications)> {
        let claude = agent == "claude";
        cmd.current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        exec_group(&mut cmd);
        let start = Instant::now();
        let mut child = cmd.spawn()?;
        let created = start.elapsed().as_micros();
        let (group, job_us) = match ExecGroup::new(&child) {
            Ok(g) => g,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.into());
            }
        };
        let attached = start.elapsed().as_micros() - created;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let guard = group.clone();
        std::thread::spawn(move || {
            let _ = child.wait();
            guard.kill();
        });
        let input = ChildStdin::from_std(stdin)?;
        let output = ChildStdout::from_std(stdout)?;
        let pending: Pending = Default::default();
        let replies = pending.clone();
        let acceptance = crate::providers::cursor::Acceptance::default();
        let observer = acceptance.clone();
        let (tx, events) = mpsc::channel(256);
        let notifications = tx.downgrade();
        let replay = (agent == "cursor").then(|| {
            Arc::new(Mutex::new(
                crate::providers::orca_acp_replay::Replay::default(),
            ))
        });
        let capture = replay.clone();
        tokio::spawn(async move {
            let budget = claude.then(|| Arc::new(tokio::sync::Semaphore::new(32 << 20)));
            let mut overflow = false;
            let mut records = pi_rpc::codec::JsonlReader::new(output, 16 << 20);
            while let Ok(Some((mut v, size))) = records.next().await {
                if capture
                    .as_ref()
                    .is_some_and(|r| r.lock().unwrap().capture(&mut v, size))
                {
                    continue;
                }
                observer.observe(&v);
                if claude && v["type"] == "control_response" {
                    if let Some(id) = response_id(&v["response"]["request_id"])
                        && let Some(sender) = replies.lock().unwrap().remove(&id)
                    {
                        let _ = sender.send(v["response"].take());
                    }
                    continue;
                }
                if !claude
                    && v.get("method").is_none()
                    && (v.get("result").is_some()
                        || v.get("error").is_some()
                        || v["type"] == "response")
                    && let Some(id) = response_id(&v["id"])
                    && let Some(sender) = replies.lock().unwrap().remove(&id)
                {
                    let _ = sender.send(v);
                    continue;
                }
                if let Some(bytes) = &budget {
                    // The consumer can hold the session lock while waiting for a control reply.
                    if !try_notify(&tx, bytes, v, size) {
                        overflow = !tx.is_closed();
                        break;
                    }
                } else if tx.send(Incoming::Notification(v, None)).await.is_err() {
                    break;
                }
            }
            replies.lock().unwrap().clear();
            observer.close();
            if overflow {
                let _ = tx.send(Incoming::Overflow).await;
            }
        });
        Ok((
            Self {
                claude_models: Default::default(),
                notifications,
                replay,
                acceptance,
                input: Some(input).into(),
                group,
                pending,
                seq: AtomicU64::new(1),
                spawn_us: [created, job_us, attached.saturating_sub(job_us)],
            },
            events,
        ))
    }
    pub async fn write(&self, v: V) -> Result<()> {
        let mut bytes = serde_json::to_vec(&v)?;
        ensure!(bytes.len() <= 24 << 20, "请求过大");
        bytes.push(b'\n');
        timeout(
            Duration::from_secs(5),
            self.input
                .lock()
                .await
                .as_mut()
                .ok_or(AgentError::Disconnected)?
                .write_all(&bytes),
        )
        .await
        .map_err(|_| AgentError::Timeout)?
        .map_err(|_| AgentError::Disconnected)?;
        Ok(())
    }
    pub(crate) fn take_replay(&self) -> crate::providers::orca_acp_replay::Replay {
        self.replay
            .as_ref()
            .map(|r| std::mem::take(&mut *r.lock().unwrap()))
            .unwrap_or_default()
    }
    pub async fn call(&self, method: &str, mut params: V) -> Result<V> {
        let id = self.seq.fetch_add(1, Ordering::Relaxed);
        if matches!(method, "initialize" | "session/load" | "session/resume")
            && let Some(r) = &self.replay
        {
            r.lock()
                .unwrap()
                .begin(id, params["sessionId"].as_str().unwrap_or_default());
        }
        let msg = if let Some(name) = method.strip_prefix("claude:") {
            params["subtype"] = json!(name);
            json!({"type":"control_request","request_id":id.to_string(),"request":params})
        } else if let Some(name) = method.strip_prefix("pi:") {
            params["id"] = json!(id.to_string());
            params["type"] = json!(name);
            params
        } else {
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        };
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let result = timeout(Duration::from_secs(25), async {
            self.write(msg).await?;
            let mut v = rx.await.map_err(|_| AgentError::Disconnected)?;
            if method.starts_with("claude:") {
                ensure!(v["subtype"] == "success", "Claude Code 控制请求失败");
                return Ok(v["response"].take());
            }
            if !v["error"].is_null() || v["success"] == false {
                if crate::providers::cursor::services_failed(method, &v["error"]) {
                    return Err(AgentError::CursorServices.into());
                }
                let message = v["error"]["message"].as_str().or(v["error"].as_str());
                return Err(AgentError::reply(message.unwrap_or("Agent 请求失败")).into());
            }
            Ok(if method.starts_with("pi:") {
                v["data"].take()
            } else {
                v["result"].take()
            })
        })
        .await;
        self.pending.lock().unwrap().remove(&id);
        result.map_err(|_| AgentError::Timeout)?
    }
}
impl Drop for Pipe {
    fn drop(&mut self) {
        self.group.kill();
    }
}
