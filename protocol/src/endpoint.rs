use serde::{Deserialize, Serialize};
use std::{
    env, io,
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};

pub fn request_remote_restart(dir: &std::path::Path) -> io::Result<()> {
    std::fs::write(dir.join("restart-remotes.once"), b"restart")
}

pub fn take_remote_restart(dir: &std::path::Path) -> bool {
    let path = dir.join("restart-remotes.once");
    let Ok(modified) = std::fs::metadata(&path).and_then(|m| m.modified()) else {
        return false;
    };
    std::fs::remove_file(path).is_ok()
        && modified
            .elapsed()
            .is_ok_and(|age| age < Duration::from_secs(60))
}

#[test]
fn remote_restart_is_consumed_once() {
    let dir = std::env::temp_dir().join(format!("tedr-restart-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    assert!(!take_remote_restart(&dir));
    request_remote_restart(&dir).unwrap();
    assert!(take_remote_restart(&dir));
    assert!(!take_remote_restart(&dir));
    std::fs::remove_dir(dir).unwrap();
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Endpoint {
    pub path: String,
    pub token: String,
    pub pid: u32,
}

pub fn root() -> PathBuf {
    env::var_os("TEDR_RUST_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(
                env::var_os(if cfg!(windows) {
                    "LOCALAPPDATA"
                } else {
                    "HOME"
                })
                .expect("data directory"),
            )
            .join(".tedr-rust")
        })
}
#[cfg(windows)]
type Stream = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(unix)]
type Stream = tokio::net::UnixStream;
async fn existing() -> io::Result<(Stream, String)> {
    let e: Endpoint = serde_json::from_slice(&std::fs::read(root().join("endpoint.json"))?)?;
    #[cfg(windows)]
    let stream = tokio::net::windows::named_pipe::ClientOptions::new().open(&e.path)?;
    #[cfg(unix)]
    let stream = tokio::net::UnixStream::connect(e.path).await?;
    Ok((stream, e.token))
}
pub async fn open() -> io::Result<(Stream, String)> {
    if let Ok(c) = existing().await {
        return Ok(c);
    }
    let path = env::current_exe()?.with_file_name(format!("tedr-core{}", env::consts::EXE_SUFFIX));
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(35)).await;
        if let Ok(c) = existing().await {
            return Ok(c);
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}
