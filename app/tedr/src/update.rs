use std::{io, path::PathBuf};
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
    let acquire = |path: PathBuf| -> io::Result<std::fs::File> {
        let file = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(std::fs::TryLockError::WouldBlock) if started.elapsed().as_secs() < 15 => {
                    std::thread::sleep(std::time::Duration::from_millis(100))
                }
                Err(e) => return Err(e.into()),
            }
        }
    };
    let desktop = acquire(std::env::temp_dir().join("tedr-desktop.lock"))?;
    let core = acquire(tedr_protocol::endpoint::root().join("core.lock"))?;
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
fn missing_desktop_leaves_old_pair() {
    let dir = std::env::temp_dir().join(tedr_protocol::new_machine_id());
    std::fs::create_dir(&dir).unwrap();
    for file in ["tedr-core.exe", "tedr.exe"] {
        std::fs::write(dir.join(file), b"old").unwrap();
    }
    std::fs::write(dir.join("tedr-core.exe.new"), b"new").unwrap();
    assert!(replace_pair(&dir, std::time::Instant::now()).is_err());
    for file in ["tedr-core.exe", "tedr.exe"] {
        assert_eq!(std::fs::read(dir.join(file)).unwrap(), b"old");
        std::fs::remove_file(dir.join(file)).unwrap();
    }
    std::fs::remove_dir(dir).unwrap();
}
