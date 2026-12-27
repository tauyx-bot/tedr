use crate::platform::{ExecGroup, exec_group};
use anyhow::{Result, anyhow, bail, ensure};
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

type Pending = Arc<Mutex<HashMap<String, oneshot::Sender<V>>>>;
pub struct Pipe {
    pub(crate) acceptance: crate::providers::cursor::Acceptance,
    input: tokio::sync::Mutex<Option<ChildStdin>>,
    group: ExecGroup,
    pending: Pending,
    seq: AtomicU64,
    pub spawn_us: [u128; 3],
}

fn program(agent: &str) -> Result<Command> {
    ensure!(
        matches!(agent, "codex" | "pi" | "cursor" | "cursor-cli"),
        "不支持的 Agent"
    );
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
            "cursor-cli" => (
                "cursor-agent",
                &[
                    "--print",
                    "--output-format",
                    "stream-json",
                    "--stream-partial-output",
                ],
            ),
            _ => ("cursor-agent", &["acp"]),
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
            .ok_or_else(|| anyhow!("未找到 {bin}"))?;
        let mut cmd = Command::new(file);
        cmd.args(args);
        Ok(cmd)
    }
}
impl Pipe {
    pub fn spawn(agent: &str, cwd: &Path) -> Result<(Self, mpsc::Receiver<V>)> {
        Self::spawn_command(program(agent)?, cwd)
    }
    pub fn cli(cwd: &Path, id: &str, model: &str) -> Result<(Self, mpsc::Receiver<V>)> {
        uuid::Uuid::parse_str(id)?;
        let mut cmd = program("cursor-cli")?;
        cmd.args(["--resume", id]);
        if !model.is_empty() {
            ensure!(
                !model.starts_with('-')
                    && model
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-_/:".contains(&b))
            );
            cmd.args(["--model", model]);
        }
        Self::spawn_command(cmd, cwd)
    }
    pub async fn finish_input(&self, text: &str) -> Result<()> {
        let mut input = self
            .input
            .lock()
            .await
            .take()
            .ok_or_else(|| anyhow!("输入已关闭"))?;
        timeout(Duration::from_secs(5), input.write_all(text.as_bytes())).await??;
        Ok(())
    }
    fn spawn_command(mut cmd: Command, cwd: &Path) -> Result<(Self, mpsc::Receiver<V>)> {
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
        tokio::spawn(async move {
            let mut records = pi_rpc::codec::JsonlReader::new(output, 16 << 20);
            while let Ok(Some((v, _))) = records.next().await {
                observer.observe(&v);
                if v.get("method").is_none()
                    && (v.get("result").is_some()
                        || v.get("error").is_some()
                        || v["type"] == "response")
                {
                    let key = v["id"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| v["id"].to_string());
                    if let Some(sender) = replies.lock().unwrap().remove(&key) {
                        let _ = sender.send(v);
                        continue;
                    }
                }
                if tx.send(v).await.is_err() {
                    break;
                }
            }
            replies.lock().unwrap().clear();
            observer.close();
        });
        Ok((
            Self {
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
                .ok_or_else(|| anyhow!("连接已关闭"))?
                .write_all(&bytes),
        )
        .await??;
        Ok(())
    }
    pub async fn call(&self, method: &str, mut params: V) -> Result<V> {
        let id = self.seq.fetch_add(1, Ordering::Relaxed);
        let msg = if let Some(name) = method.strip_prefix("pi:") {
            params["id"] = json!(id.to_string());
            params["type"] = json!(name);
            params
        } else {
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        };
        let (tx, rx) = oneshot::channel();
        let key = id.to_string();
        self.pending.lock().unwrap().insert(key.clone(), tx);
        let result = timeout(Duration::from_secs(25), async {
            self.write(msg).await?;
            let mut v = rx.await.map_err(|_| anyhow!("Agent 连接已断开"))?;
            if !v["error"].is_null() || v["success"] == false {
                bail!(
                    "{}",
                    v["error"]["message"]
                        .as_str()
                        .or(v["error"].as_str())
                        .unwrap_or("Agent 请求失败")
                );
            }
            Ok(if method.starts_with("pi:") {
                v["data"].take()
            } else {
                v["result"].take()
            })
        })
        .await;
        self.pending.lock().unwrap().remove(&key);
        result.map_err(|_| anyhow!("{method} 请求超时"))?
    }
}
impl Drop for Pipe {
    fn drop(&mut self) {
        self.group.kill();
    }
}
