#![cfg_attr(
    all(windows, not(feature = "automation")),
    windows_subsystem = "windows"
)]
use anyhow::{Result, ensure};
#[cfg(not(any(feature = "automation", feature = "isolated-history")))]
use std::path::PathBuf;
use std::{env, fs, sync::Arc};
use tedr_core::{runtime::Core, transport::serve};
use tedr_protocol::endpoint::{Endpoint, root};
use uuid::Uuid;
#[cfg(feature = "automation")]
mod mock;

fn main() -> Result<()> {
    #[cfg(feature = "automation")]
    {
        ensure!(
            env::var_os("TEDR_RUST_HOME").is_some(),
            "isolated test directory required"
        );
        if env::args().nth(1).as_deref() == Some("--mock") {
            return mock::run();
        }
        unsafe {
            env::remove_var("CODEX_HOME");
            env::remove_var("PI_CODING_AGENT_DIR");
        }
    }
    #[cfg(unix)]
    unsafe {
        libc::umask(0o077);
    }
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(run())
}
async fn run() -> Result<()> {
    #[cfg(feature = "isolated-history")]
    ensure!(
        env::var_os("TEDR_RUST_HOME").is_some(),
        "isolated test directory required"
    );
    let dir = root();
    ensure!(dir.is_absolute());
    fs::create_dir_all(&dir)?;
    let args = env::args().collect::<Vec<_>>();
    #[cfg(unix)]
    if args.get(1).is_some_and(|s| s == "--bootstrap") {
        return tedr_core::machines::bootstrap::manage(&dir, &args[2]);
    }
    #[cfg(all(unix, feature = "automation"))]
    if args.get(1).is_some_and(|s| s == "--clean-test") {
        return tedr_core::machines::bootstrap::manage(&dir, "clean");
    }
    if args.get(1).is_some_and(|s| s == "--register") {
        ensure!(args.len() == 5, "--register id alias ip");
        let t = tedr_core::machines::Target {
            id: args[2].clone(),
            alias: args[3].clone(),
            address: args[4].parse()?,
        };
        t.validate()?;
        return tedr_core::storage::Store::open(&dir)?
            .put("machines", &t.id, &serde_json::to_value(&t)?)
            .await;
    }
    let lock = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("core.lock"))?;
    lock.try_lock()?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    #[cfg(any(feature = "automation", feature = "isolated-history"))]
    let home = dir.clone();
    #[cfg(not(any(feature = "automation", feature = "isolated-history")))]
    let home = PathBuf::from(
        env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .ok_or_else(|| anyhow::anyhow!("home not found"))?,
    );
    let core = Core::start(dir.clone(), home).await?;
    #[cfg(unix)]
    if args.get(1).is_some_and(|s| s == "--listen") {
        tedr_core::machines::listen(
            core.clone(),
            args[2].parse()?,
            &token,
            tedr_core::machines::bootstrap::fingerprint(&env::current_exe()?)?,
        )
        .await?;
    }
    #[cfg(windows)]
    tedr_core::machines::coordinate(&core).await?;
    #[cfg(windows)]
    let path = format!(r"\\.\pipe\tedr-{}", Uuid::new_v4());
    #[cfg(windows)]
    let mut listener = pipe(&path, true)?;
    #[cfg(unix)]
    let path = dir.join("runtime.sock").to_string_lossy().into_owned();
    #[cfg(unix)]
    let listener = {
        let _ = fs::remove_file(&path);
        tokio::net::UnixListener::bind(&path)?
    };
    let info = Endpoint {
        token: token.clone(),
        pid: std::process::id(),
        path: path.clone(),
    };
    fs::write(dir.join("endpoint.tmp"), serde_json::to_vec(&info)?)?;
    fs::rename(dir.join("endpoint.tmp"), dir.join("endpoint.json"))?;
    loop {
        #[cfg(windows)]
        let socket = {
            tokio::select! {res=listener.connect()=>res?,_=core.shutdown.notified()=>return Ok(())};
            std::mem::replace(&mut listener, pipe(&path, false)?)
        };
        #[cfg(unix)]
        let socket = listener.accept().await?.0;
        let app = Arc::clone(&core);
        let token = token.clone();
        tokio::spawn(async move {
            if let Err(e) = serve(socket, app, &token).await {
                eprintln!("IPC: {e}");
            }
        });
    }
}
#[cfg(windows)]
fn pipe(path: &str, first: bool) -> Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SECURITY_ATTRIBUTES,
        },
    };
    let sddl: Vec<u16> = "D:P(A;;GA;;;OW)\0".encode_utf16().collect();
    let mut sa = SECURITY_ATTRIBUTES::default();
    sa.nLength = std::mem::size_of_val(&sa) as u32;
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut sa.lpSecurityDescriptor,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        let server = tokio::net::windows::named_pipe::ServerOptions::new()
            .reject_remote_clients(true)
            .first_pipe_instance(first)
            .create_with_security_attributes_raw(
                path,
                (&mut sa as *mut SECURITY_ATTRIBUTES).cast(),
            );
        LocalFree(sa.lpSecurityDescriptor);
        Ok(server?)
    }
}
