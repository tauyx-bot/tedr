use std::{io, path::PathBuf};

#[cfg(not(feature = "automation"))]
pub fn desktop_lock(deadline: std::time::Instant) -> io::Result<std::fs::File> {
    acquire(std::env::temp_dir().join("tedr-desktop.lock"), deadline)
}

#[cfg(any(test, not(feature = "automation")))]
fn acquire(path: PathBuf, deadline: std::time::Instant) -> io::Result<std::fs::File> {
    let file = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

#[test]
fn instance_lock_distinguishes_contention_from_open_failure() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("instance.lock");
    let now = std::time::Instant::now();
    let held = acquire(path.clone(), now)?;
    assert_eq!(
        acquire(path.clone(), now).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    drop(held);
    drop(acquire(path, now)?);
    assert_eq!(
        acquire(temp.path().join("missing/lock"), now)
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    temp.close()
}
fn staged() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe
        .parent()
        .and_then(|p| p.parent())
        .ok_or(io::ErrorKind::InvalidInput)?;
    Ok(dir.join("next/release"))
}
pub fn ready() -> bool {
    !cfg!(feature = "automation")
        && staged().is_ok_and(|path| {
            path.join("tedr.exe").is_file()
                && path.join("tedr-core.exe").is_file()
                && path.join("ready").is_file()
        })
}
pub fn schedule() -> io::Result<()> {
    if !ready() {
        return Err(io::ErrorKind::NotFound.into());
    }
    std::process::Command::new(staged()?.join("tedr.exe"))
        .arg("--apply-built-update")
        .spawn()?;
    Ok(())
}
#[cfg(all(windows, not(feature = "automation")))]
pub fn apply() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let source = exe.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let target = source
        .parent()
        .and_then(|d| d.parent())
        .ok_or(io::ErrorKind::InvalidInput)?;
    if source != target.join("next/release") || !source.join("ready").is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let dest = target.join("release");
    let started = std::time::Instant::now();
    let deadline = started + std::time::Duration::from_secs(15);
    let desktop = desktop_lock(deadline)?;
    let core = acquire(tedr_protocol::endpoint::root().join("core.lock"), deadline)?;
    for name in ["tedr.exe", "tedr-core.exe"] {
        std::fs::copy(source.join(name), dest.join(format!("{name}.new")))?;
    }
    replace_pair(&dest, started)?;
    std::fs::remove_file(source.join("ready"))?;
    drop(core);
    drop(desktop);
    std::process::Command::new(dest.join("tedr.exe")).spawn()?;
    Ok(())
}

#[cfg(any(test, all(windows, not(feature = "automation"))))]
fn replace_pair(dir: &std::path::Path, started: std::time::Instant) -> io::Result<()> {
    let core = dir.join("tedr-core.exe");
    let prior = dir.join("tedr-core.exe.swapping");
    let install = |name: &str| -> io::Result<()> {
        let new = dir.join(format!("{name}.new"));
        while let Err(e) = std::fs::rename(&new, dir.join(name)) {
            if started.elapsed().as_secs() >= 15 || e.kind() != io::ErrorKind::PermissionDenied {
                return Err(e);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Ok(())
    };
    std::fs::hard_link(&core, &prior)?;
    if let Err(e) = install("tedr-core.exe") {
        std::fs::remove_file(prior)?;
        return Err(e);
    }
    if let Err(e) = install("tedr.exe") {
        std::fs::rename(prior, core)?;
        return Err(e);
    }
    std::fs::remove_file(prior)
}
#[test]
fn missing_desktop_leaves_old_pair() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    for file in ["tedr-core.exe", "tedr.exe"] {
        std::fs::write(dir.join(file), b"old")?;
    }
    std::fs::write(dir.join("tedr-core.exe.new"), b"new")?;
    assert_eq!(
        replace_pair(dir, std::time::Instant::now())
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    for file in ["tedr-core.exe", "tedr.exe"] {
        assert_eq!(std::fs::read(dir.join(file))?, b"old");
    }
    assert_eq!(dir.read_dir()?.count(), 2);
    temp.close()
}
