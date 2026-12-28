use super::{RemoteEndpoint, Target};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

pub fn fingerprint(path: &std::path::Path) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(std::fs::read(path)?)))
}
impl Target {
    pub fn validate(&self) -> Result<()> {
        for s in [&self.id, &self.alias] {
            ensure!(
                !s.is_empty()
                    && s.len() <= 80
                    && !s.starts_with('-')
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
                "无效机器标识"
            );
        }
        ensure!(
            self.id != "local" && self.address.is_private(),
            "仅支持局域网 IPv4"
        );
        #[cfg(feature = "automation")]
        ensure!(
            matches!(
                (self.alias.as_str(), self.address.octets()),
                ("ubuntu26", [192, 168, 5, 121]) | ("180ubuntu", [192, 168, 5, 180])
            ),
            "未授权的实验目标"
        );
        Ok(())
    }
    fn location(&self) -> Result<String> {
        #[cfg(feature = "automation")]
        {
            let n = std::env::var("TEDR_TEST_RUN")?;
            ensure!(n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit()));
            Ok(format!("/tmp/tedr-rs-{n}"))
        }
        #[cfg(not(feature = "automation"))]
        {
            Ok("$HOME/.tedr-rust".into())
        }
    }
    pub(super) async fn ssh(&self, script: &str, body: Option<Vec<u8>>) -> Result<Vec<u8>> {
        self.validate()?;
        let mut cmd = Command::new("ssh");
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        let command = format!("sh -c '{}'", script.replace('\'', "'\\''"));
        cmd.args([
            "-T",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oUpdateHostKeys=no",
            "-oConnectTimeout=5",
            "-oClearAllForwardings=yes",
            "--",
            &self.alias,
            &command,
        ]);
        let mut child = cmd
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let result = timeout(Duration::from_secs(35), async move {
            let mut input = child.stdin.take().unwrap();
            if let Some(data) = body {
                input.write_all(&data).await?;
            }
            drop(input);
            child.wait_with_output().await
        })
        .await??;
        ensure!(
            result.status.success(),
            "远端引导失败：{}",
            String::from_utf8_lossy(&result.stderr)
                .chars()
                .take(200)
                .collect::<String>()
        );
        Ok(result.stdout)
    }
    pub async fn bootstrap(&self) -> Result<RemoteEndpoint> {
        self.bootstrap_once(false).await
    }
    pub(super) async fn bootstrap_once(&self, restart: bool) -> Result<RemoteEndpoint> {
        self.validate()?;
        let dir = self.location()?;
        let path = std::env::var_os("TEDR_LINUX_CORE")
            .map(PathBuf::from)
            .unwrap_or(std::env::current_exe()?.with_file_name("tedr-core-linux"));
        let data = tokio::fs::read(&path)
            .await
            .with_context(|| format!("缺少 Linux 编译产物 {}", path.display()))?;
        let build = format!("{:x}", Sha256::digest(&data));
        let setup = format!(
            r#"set -eu; umask 077; d="{dir}"; mkdir -p "$d"; cd "$d"; export TEDR_RUST_HOME="$d"; export PATH="$HOME/.local/bin:$HOME/bin:$PATH"; "#
        );
        let current = self
            .ssh(
                &format!("{setup}if [ -x ./tedr-core ]; then sha256sum ./tedr-core; fi"),
                None,
            )
            .await?;
        if !String::from_utf8_lossy(&current).starts_with(&build) {
            let tmp = format!("incoming-{}", uuid::Uuid::new_v4());
            self.ssh(&format!("{setup}cat > {tmp}; echo '{build}  {tmp}' | sha256sum -c - >/dev/null; chmod 700 {tmp}; mv {tmp} tedr-core"),Some(data)).await?;
        }
        let flag = if restart { "TEDR_RESTART_ONCE=1 " } else { "" };
        let out = self
            .ssh(
                &format!("{setup}{flag}exec ./tedr-core --bootstrap {}", self.address),
                None,
            )
            .await?;
        let info: RemoteEndpoint = serde_json::from_slice(&out)?;
        ensure!(
            info.address == self.address
                && info.build == build
                && info.token.len() == 64
                && info.port != 0,
            "远端实例不匹配"
        );
        Ok(info)
    }
    #[cfg(feature = "automation")]
    pub async fn cleanup_test(&self) -> Result<()> {
        self.validate()?;
        let dir = self.location()?;
        self.ssh(
            &format!("cd {dir} && TEDR_RUST_HOME={dir} ./tedr-core --clean-test"),
            None,
        )
        .await?;
        Ok(())
    }
}

#[cfg(unix)]
pub fn manage(dir: &std::path::Path, arg: &str) -> Result<()> {
    use std::{env, fs, os::unix::process::CommandExt, thread::sleep};
    let exe = env::current_exe()?;
    let build = fingerprint(&exe)?;
    let endpoint = dir.join("remote.json");
    let read = || {
        fs::read(&endpoint)
            .ok()
            .and_then(|b| serde_json::from_slice::<RemoteEndpoint>(&b).ok())
    };
    let owns = |pid: u32| {
        pid > 1
            && fs::read_link(format!("/proc/{pid}/cwd")).ok().as_deref() == Some(dir)
            && fs::read_link(format!("/proc/{pid}/exe"))
                .ok()
                .is_some_and(|p| {
                    p == exe || p == PathBuf::from(format!("{} (deleted)", exe.display()))
                })
    };
    if let Some(old) = read()
        && owns(old.pid)
    {
        if old.address.to_string() == arg
            && old.build == build
            && env::var_os("TEDR_RESTART_ONCE").is_none()
        {
            println!("{}", serde_json::to_string(&old)?);
            return Ok(());
        }
        unsafe {
            libc::kill(old.pid as i32, libc::SIGTERM);
        }
        for _ in 0..100 {
            if !owns(old.pid) {
                break;
            }
            sleep(Duration::from_millis(40));
        }
        ensure!(!owns(old.pid), "旧实例仍在运行");
    }
    #[cfg(feature = "automation")]
    if arg == "clean" {
        let name = dir.file_name().and_then(|s| s.to_str()).unwrap_or("");
        ensure!(
            dir.parent() == Some(std::path::Path::new("/tmp"))
                && dir.canonicalize()? == dir
                && name
                    .strip_prefix("tedr-rs-")
                    .is_some_and(|n| n.len() == 32 && n.bytes().all(|v| v.is_ascii_hexdigit()))
                && exe == dir.join("tedr-core")
        );
        let lock = fs::OpenOptions::new()
            .write(true)
            .open(dir.join("core.lock"))?;
        // /proc can lose the executable link before the kernel releases file locks.
        let until = std::time::Instant::now() + Duration::from_secs(4);
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < until => {
                    sleep(Duration::from_millis(40))
                }
                Err(e) => return Err(e.into()),
            }
        }
        env::set_current_dir("/tmp")?;
        fs::remove_dir_all(dir)?;
        return Ok(());
    }
    let ip: std::net::Ipv4Addr = arg.parse()?;
    ensure!(ip.is_private());
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(["--listen", arg])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let mut child = cmd.spawn()?;
    for _ in 0..200 {
        if let Some(v) = read()
            && v.build == build
            && v.address == ip
            && owns(v.pid)
        {
            println!("{}", serde_json::to_string(&v)?);
            return Ok(());
        }
        if child.try_wait()?.is_some() {
            break;
        }
        sleep(Duration::from_millis(25));
    }
    anyhow::bail!("启动远端 Core 超时")
}
