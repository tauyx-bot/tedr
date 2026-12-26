use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::sync_channel;
use std::time::Duration;

#[test]
fn node_snapshot() -> Result<(), Box<dyn std::error::Error>> {
    let mut node = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "--input-type=module",
            "-e",
            r#"
            import { gateway } from '../backend/src/server.ts';
            import demo from './demo.json' with { type: 'json' };
            const {server} = gateway('test-only', demo);
            server.listen(0, '127.0.0.1', () => console.log(server.address().port));
            setTimeout(() => process.exit(1), 5000).unref();
        "#,
        ])
        .stdout(Stdio::piped())
        .spawn()?;
    let mut port = String::new();
    BufReader::new(node.stdout.take().ok_or("missing stdout")?).read_line(&mut port)?;
    let (tx, rx) = sync_channel(1);
    let port = port.trim().parse()?;
    let worker = std::thread::spawn(move || tedr_protocol::read_session(&tx, port, "test-only"));
    let result = rx.recv_timeout(Duration::from_secs(4));
    let _ = node.kill();
    node.wait()?;
    worker.join().map_err(|_| "reader failed")?;
    let tedr_protocol::Update::Snapshot(snapshot) = result? else {
        return Err("missing snapshot".into());
    };
    assert_eq!(snapshot.machines.len(), 3);
    assert_eq!(snapshot.sessions[1].machine_id, "linux");
    Ok(())
}
