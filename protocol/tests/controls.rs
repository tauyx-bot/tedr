use std::{
    env,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tedr_protocol::{
    Update,
    control::{Action, Reply, submit},
    terminal::{Event, Terminal},
};

#[test]
fn control_gateway() -> Result<(), Box<dyn std::error::Error>> {
    let mut node = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg("tests/isolated.mjs")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut line = String::new();
    BufReader::new(node.stdout.take().ok_or("no pipe")?).read_line(&mut line)?;
    let data: serde_json::Value = serde_json::from_str(&line)?;
    let status = Command::new(env::current_exe()?)
        .args(["--ignored", "--exact", "isolated_client"])
        .env("TEDR_PORT", data["port"].to_string())
        .env("TEDR_TOKEN", data["token"].as_str().ok_or("missing token")?)
        .env("TEDR_NODE", data["node"].as_str().ok_or("missing runtime")?)
        .current_dir(data["cwd"].as_str().ok_or("missing cwd")?)
        .status()?;
    drop(node.stdin.take());
    assert!(node.wait()?.success());
    assert!(status.success());
    Ok(())
}

#[test]
#[ignore = "only run from the isolated parent"]
fn isolated_client() -> Result<(), Box<dyn std::error::Error>> {
    let node = env::var("TEDR_NODE")?;
    let rx = tedr_protocol::connect();
    let timeout = Duration::from_secs(6);
    let machine = loop {
        if let Update::Snapshot(s) = rx.recv_timeout(timeout)?
            && !s.machines.is_empty()
        {
            break s.machines[0].id.clone();
        }
    };
    let run = Action::Run {
        argv: vec![node, "mock.cjs".into()],
        cwd: Some(env::current_dir()?.display().to_string()),
    };
    let created = submit(&machine, None, run).recv_timeout(timeout)?;
    let Reply::Started(session) = created else {
        panic!("{created:?}")
    };
    let wait = |status: &str| -> Result<(), Box<dyn std::error::Error>> {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if let Update::Snapshot(s) = rx
                .recv_timeout(timeout)
                .map_err(|_| format!("waiting for {status}"))?
                && s.sessions
                    .iter()
                    .any(|t| t.id == session && t.status == status)
            {
                return Ok(());
            }
        }
        Err("missing state".into())
    };
    wait("idle")?;
    let stream = tedr_protocol::timeline::Timeline::open(&machine, &session);
    let expected: Vec<tedr_protocol::timeline::Batch> =
        serde_json::from_str(include_str!("../fixtures/timeline.json"))?;
    for want in expected {
        let start = Instant::now();
        let batch = loop {
            if let Some(batch) = stream.poll() {
                break batch;
            }
            assert!(start.elapsed() < timeout, "missing timeline frame");
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(batch.reset, want.reset);
        assert_eq!(batch.stale, want.stale);
        assert_eq!(batch.reason, want.reason);
        assert_eq!(batch.entries, want.entries);
    }
    drop(stream);
    let terminal = Terminal::open(&machine, &session, 80, 24);
    let start = Instant::now();
    let mut text = String::new();
    while !text.contains("PROBE_ACK") {
        assert!(start.elapsed() < timeout, "missing terminal ACK");
        match terminal.poll() {
            Some(Event::Connected) => {
                assert!(terminal.resize(90, 30));
                assert!(terminal.write(vec![33, 13]));
            }
            Some(Event::Data(bytes)) => text.push_str(&String::from_utf8_lossy(&bytes)),
            None => thread::sleep(Duration::from_millis(5)),
            other => panic!("{other:?}"),
        }
    }
    drop(terminal);
    wait("working")?;
    let reset = Action::Interrupt {
        confirm_unknown: false,
    };
    assert_eq!(
        submit(&machine, Some(&session), reset).recv_timeout(timeout)?,
        Reply::Interrupted
    );
    wait("idle")?;
    let path = env::current_dir()?.join("attachment.bin");
    std::fs::write(&path, [0, 1, 2, 255])?;
    let upload = submit(&machine, Some(&session), Action::Put { path }).recv_timeout(timeout)?;
    let Reply::Uploaded(file) = upload else {
        panic!("{upload:?}")
    };
    assert_eq!(std::fs::read(file)?, [0, 1, 2, 255]);
    let send = Action::Send {
        text: "example-input".into(),
    };
    assert_eq!(
        submit(&machine, Some(&session), send)
            .recv_timeout(timeout)
            .map_err(|_| "sending text")?,
        Reply::Queued
    );
    wait("working")?;
    assert_eq!(
        std::fs::read_to_string("keys")?
            .matches("example-input")
            .count(),
        1
    );
    let interrupt = Action::Interrupt {
        confirm_unknown: false,
    };
    let later = Action::Send { text: "queued-next".into() };
    assert_eq!(submit(&machine,Some(&session),later).recv_timeout(timeout)?,Reply::Queued);
    assert!(!std::fs::read_to_string("keys")?.contains("queued-next"));
    assert_eq!(
        submit(&machine, Some(&session), interrupt).recv_timeout(timeout)?,
        Reply::Interrupted
    );
    wait("idle")?;
    wait("working")?;
    assert_eq!(std::fs::read_to_string("keys")?.matches("queued-next").count(),1);
    Ok(())
}
