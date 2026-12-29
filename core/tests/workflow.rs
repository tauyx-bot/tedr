#![cfg(feature = "automation")]
use anyhow::{Result, ensure};
use serde_json::{Value as V, json};
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tedr_core::{machines::Target, storage::Store};
use tedr_protocol::{endpoint::Endpoint, frame, wire};
use tokio::{
    io::AsyncWriteExt,
    time::{sleep, timeout},
};
#[cfg(windows)]
type Stream = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(unix)]
type Stream = tokio::net::UnixStream;
#[path = "workflow/recovery.rs"]
mod recovery;
struct Backend {
    child: Child,
    s: Stream,
    seq: u64,
    events: Vec<V>,
    recent: std::collections::VecDeque<&'static str>,
}
impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Backend {
    async fn launch(dir: &Path) -> Result<Self> {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tedr-core"));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .env("TEDR_RUST_HOME", dir)
            .stdin(Stdio::null())
            .spawn()?;
        for _ in 0..100 {
            sleep(Duration::from_millis(25)).await;
            ensure!(child.try_wait()?.is_none(), "Core exited");
            if let Ok(b) = std::fs::read(dir.join("endpoint.json"))
                && let Ok(e) = serde_json::from_slice::<Endpoint>(&b)
                && e.pid == child.id()
            {
                #[cfg(windows)]
                let s = tokio::net::windows::named_pipe::ClientOptions::new().open(&e.path);
                #[cfg(unix)]
                let s = Stream::connect(&e.path).await;
                if let Ok(mut s) = s {
                    s.write_all(&frame(&json!({"method":"hello","token":e.token})))
                        .await?;
                    let mut backend = Self {
                        child,
                        s,
                        seq: 0,
                        events: vec![],
                        recent: Default::default(),
                    };
                    let snap = backend.read().await?;
                    assert_eq!(snap["type"], "snapshot");
                    backend.events.push(snap);
                    return Ok(backend);
                }
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        anyhow::bail!("No IPC")
    }
    async fn read(&mut self) -> Result<V> {
        let (_, _, b) = timeout(Duration::from_secs(6), wire::read_frame(&mut self.s))
            .await
            .map_err(|_| anyhow::anyhow!("timeout request={} recent={:?}", self.seq, self.recent))??
            .ok_or_else(|| anyhow::anyhow!("disconnected recent={:?}", self.recent))?;
        let event: V = serde_json::from_slice(&b)?;
        if self.recent.len() == 16 {
            self.recent.pop_front();
        }
        self.recent.push_back(match event["type"].as_str() {
            Some("snapshot") => "snapshot",
            Some("patch") => "patch",
            _ if event["data"]["ok"] == false => "rejected",
            _ if event["id"].is_number() => "reply",
            _ => "event",
        });
        Ok(event)
    }
    async fn send(&mut self, v: V) -> Result<()> {
        self.s.write_all(&frame(&v)).await?;
        Ok(())
    }
    async fn wait(&mut self, f: impl Fn(&V) -> bool) -> Result<V> {
        loop {
            if let Some(i) = self.events.iter().position(&f) {
                return Ok(self.events.remove(i));
            }
            let v = self.read().await?;
            if f(&v) {
                return Ok(v);
            }
            self.events.push(v);
        }
    }
    async fn request(&mut self, method: &str, data: V) -> Result<V> {
        self.seq += 1;
        let id = self.seq;
        self.send(json!({"method":method,"id":id,"data":data}))
            .await?;
        Ok(self.wait(|v| v["id"] == id).await?["data"].take())
    }
    async fn control(&mut self, mut data: V) -> Result<V> {
        data["machineId"] = json!("local");
        data["requestId"] = json!(uuid::Uuid::new_v4().to_string());
        self.request("control", data).await
    }
    async fn call(&mut self, data: V) -> Result<V> {
        let r = self.control(data).await?;
        ensure!(
            r["ok"] == true,
            "control failed request={} recent={:?}",
            self.seq,
            self.recent
        );
        Ok(r)
    }
    async fn watch(&mut self, id: &str, sub: u64) -> Result<V> {
        self.send(json!({"method":"watch","sub":sub,"data":{"machineId":"local","sessionId":id}}))
            .await?;
        self.wait(|v| v["sub"] == sub && v["data"]["reset"] == true)
            .await
    }
}
fn entries(v: &V) -> &[V] {
    v["data"]["entries"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}
fn has(v: &V, sub: u64, word: &str) -> bool {
    v["sub"] == sub
        && entries(v)
            .iter()
            .any(|e| e["text"].as_str().is_some_and(|t| t.contains(word)))
}

#[tokio::test]
async fn claude_early_notifications_and_reversed_replies() -> Result<()> {
    use tedr_core::process::{Incoming, Pipe};
    let dir = tempfile::tempdir()?;
    let (pipe, mut rx) = Pipe::mock_claude(dir.path(), env!("CARGO_BIN_EXE_tedr-core"))?;
    let (a, b) = tokio::try_join!(
        pipe.call("claude:fixture_reverse", json!({"tag":"a"})),
        pipe.call("claude:fixture_reverse", json!({"tag":"b"}))
    )?;
    assert_eq!((a, b), (json!("a"), json!("b")));
    for kind in ["system", "control_request"] {
        assert!(matches!(rx.try_recv(),Ok(Incoming::Notification(v,Some(_))) if v["type"]==kind));
    }
    Ok(())
}

async fn claude_ready(b: &mut Backend, root: &std::path::Path) -> Result<()> {
    b.call(json!({"type":"models","provider":"claude","cwd":root}))
        .await?;
    b.wait(|v| {
        v["catalogs"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|r| r["agent"] == "claude" && r["models"][0]["id"] == "mock/claude")
        })
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn claude_interrupt_followup() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut b = Backend::launch(dir.path()).await?;
    claude_ready(&mut b, dir.path()).await?;
    let reply=b.call(json!({"type":"run","argv":["claude","--model","mock/claude","interrupt-me"],"cwd":dir.path()})).await?;
    let id = reply["sessionId"].as_str().unwrap();
    let page = b.watch(id, 1).await?;
    if !has(&page, 1, "partial reply") {
        b.wait(|v| has(v, 1, "partial reply")).await?;
    }
    b.call(json!({"type":"interrupt","sessionId":id})).await?;
    recovery::idle(&mut b, id).await?;
    b.call(json!({"type":"send","sessionId":id,"text":"continue"}))
        .await?;
    recovery::idle(&mut b, id).await?;
    let page = b.watch(id, 2).await?;
    let rows = entries(&page);
    let turns = rows
        .iter()
        .filter(|r| r["kind"] == "user")
        .collect::<Vec<_>>();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0]["turn"]["status"], "interrupted");
    assert_eq!(turns[1]["turn"]["status"], "completed");
    assert!(rows.iter().any(|r| r["text"] == "partial reply"));
    assert_eq!(rows.last().unwrap()["text"], "Mock answer");
    Ok(())
}

#[tokio::test]
async fn claude_mcp_answer_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut b = Backend::launch(dir.path()).await?;
    claude_ready(&mut b, dir.path()).await?;
    let reply=b.call(json!({"type":"run","argv":["claude","--model","mock/claude","mcp-form"],"cwd":dir.path()})).await?;
    let id = reply["sessionId"].as_str().unwrap();
    let sub = 100;
    b.watch(id, sub).await?;
    let ask = b
        .wait(|v| v["sessions"][0]["questionnaire"]["questions"][0]["id"] == "count")
        .await?;
    let mut answer = json!({"type":"answer","sessionId":id,"askId":ask["sessions"][0]["questionnaire"]["id"],"answers":{"count":["bad"]}});
    ensure!(b.call(answer.clone()).await.is_err());
    answer["answers"]["count"] = json!(["3"]);
    b.call(answer.clone()).await?;
    b.wait(|v| has(v, sub, "typed form received")).await?;
    ensure!(b.call(answer).await.is_err());
    Ok(())
}

#[tokio::test]
async fn claude_same_input_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut b = Backend::launch(root).await?;
    claude_ready(&mut b, root).await?;
    let reply = b
        .call(json!({"type":"run","argv":["claude","--model","mock/claude","你好"],"cwd":root}))
        .await?;
    let id = reply["sessionId"].as_str().unwrap();
    ensure!(id.starts_with("local:claude:"));
    recovery::idle(&mut b, id).await?;
    let mismatch = b
        .control(
            json!({"type":"setting","op":"set_model","value":"mock/unconfirmed","sessionId":id}),
        )
        .await?;
    ensure!(
        mismatch["ok"] == false
            && mismatch["error"]
                .as_str()
                .is_some_and(|e| e.contains("未确认模型变更")),
        "expected Claude model confirmation rejection"
    );
    for n in 1..=3 {
        if n == 3 {
            drop(b);
            b = Backend::launch(root).await?;
            let saved = b.watch(id, 100).await?;
            assert_eq!(
                entries(&saved)
                    .iter()
                    .filter(|e| e["text"] == "Mock answer")
                    .count(),
                2
            );
            b.call(json!({"type":"check","sessionId":id})).await?;
        }
        if n > 1 {
            b.call(json!({"type":"send","sessionId":id,"text":"你好"}))
                .await?;
        }
        recovery::idle(&mut b, id).await?;
        let page = b.watch(id, n as u64).await?;
        for (kind, body) in [("user", "你好"), ("assistant", "Mock answer")] {
            let rows = entries(&page)
                .iter()
                .filter(|e| e["kind"] == kind)
                .collect::<Vec<_>>();
            assert_eq!(rows.len(), n, "{kind}: {rows:?}");
            assert!(rows.iter().all(|e| e["text"] == body));
        }
    }
    b.call(json!({"type":"send","sessionId":id,"text":"parallel-tools"}))
        .await?;
    recovery::idle(&mut b, id).await?;
    drop(b);
    let mut b = Backend::launch(root).await?;
    let page = b.watch(id, 104).await?;
    let all = entries(&page);
    assert_eq!(all.iter().filter(|v| v["kind"] == "user").count(), 4);
    assert_eq!(all.last().unwrap()["text"], "Mock answer");
    assert_eq!(all.iter().filter(|v| v["text"] == "检查文件").count(), 1);
    for (call, path, status, output) in [
        ("first", "a.txt", "completed", "found"),
        ("second", "b.txt", "failed", "missing"),
    ] {
        let rows = all
            .iter()
            .filter(|v| v["callId"] == call)
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 2, "{all:?}");
        assert_eq!(rows[0]["name"], "Read");
        assert_eq!(rows[0]["text"], path);
        assert_eq!(rows[0]["status"], status);
        assert_eq!(rows[1]["text"], output);
    }
    Ok(())
}

#[cfg(windows)]
#[tokio::test]
async fn machine_crud_and_read_only_subscription() -> Result<()> {
    use tedr_protocol::{MachineConfig, Management::*};
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let db = Store::open(root)?;
    let key = "local:codex:occupied";
    db.put(
        "sessions",
        key,
        &tedr_core::runtime::fresh(&json!({"cwd":root,"agent":"codex","native":"occupied"})),
    )
    .await?;
    drop(db);
    let mut b = Backend::launch(root).await?;
    let op = |operation: tedr_protocol::Management| json!({"type":"manage","operation":operation});
    let mut cfg = MachineConfig {
        id: "stable".into(),
        alias: "ubuntu26".into(),
        address: "192.168.5.121".parse()?,
        name: "测试机".into(),
        paused: true,
    };
    b.call(op(SaveMachine(cfg.clone()))).await?;
    b.wait(|v| v["machines"][1]["name"] == "测试机").await?;
    let mut duplicate = cfg.clone();
    duplicate.id = "other".into();
    ensure!(b.call(op(SaveMachine(duplicate))).await.is_err());
    cfg.name = "重命名".into();
    b.call(op(SaveMachine(cfg))).await?;
    drop(b);
    let mut b = Backend::launch(root).await?;
    assert_eq!(b.events[0]["machines"][1]["name"], "重命名");
    assert_eq!(b.events[0]["machines"][1]["id"], "stable");
    b.call(op(RemoveMachine("stable".into()))).await?;
    ensure!(b.call(op(RemoveMachine("local".into()))).await.is_err());
    b.send(json!({"method":"watch","sub":9,"data":{"machineId":"local","sessionId":key,"mode":"ReadOnly"}})).await?;
    b.wait(|v| v["sub"] == 9 && v["data"]["reset"] == true)
        .await?;
    sleep(Duration::from_millis(500)).await;
    b.request("ping", V::Null).await?;
    ensure!(
        !b.events
            .iter()
            .any(|v| v["type"] == "patch" && v["sessions"][0]["id"] == key)
    );
    b.watch(key, 10).await?;
    let occupied = b
        .wait(|v| v["sessions"][0]["writeState"] == "occupied")
        .await?;
    ensure!(occupied["sessions"][0]["status"] != "error");
    Ok(())
}

#[tokio::test]
async fn cursor_retries_services_before_send() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let id = "local:cursor:retry-services";
    let db = Store::open(root)?;
    let row =
        tedr_core::runtime::fresh(&json!({"agent":"cursor","native":"retry-services","cwd":root}));
    db.put("sessions", id, &row).await?;
    let mut b = Backend::launch(root).await?;
    b.call(json!({"type":"check","sessionId":id})).await?;
    b.call(json!({"type":"send","sessionId":id,"text":"hello"}))
        .await?;
    let rows = db.page(id, i64::MAX).await?.0;
    ensure!(rows.iter().filter(|r| r["kind"] == "user").count() == 1);
    Ok(())
}

#[tokio::test]
async fn excludes_terminal_history_and_respects_codex_writer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let native = uuid::Uuid::new_v4().to_string();
    let cursor = format!("local:cursor:{native}");
    let blocked = "local:codex:occupied";
    let db = Store::open(root)?;
    for (agent, id, key) in [
        ("cursor", native.as_str(), cursor.as_str()),
        ("codex", "occupied", blocked),
    ] {
        let record = json!({"cwd":root,"agent":agent,"native":id,"cli":agent=="cursor"});
        let mut saved = tedr_core::runtime::fresh(&record);
        if agent == "cursor" {
            saved["cli"] = json!(true);
            saved["path"] = json!(root.join(".cursor/chats/bucket/id/store.db"));
            db.upsert(key, vec![json!({"id":"old","kind":"user","text":"hidden"})])
                .await?;
        }
        db.put("sessions", key, &saved).await?;
    }
    drop(db);
    let mut b = Backend::launch(root).await?;
    b.request("drafts", json!(["local", blocked, "未发送"]))
        .await?;
    ensure!(
        b.call(json!({"type":"check","sessionId":blocked}))
            .await
            .is_err()
    );
    b.wait(|v| v["sessions"][0]["id"] == blocked && v["sessions"][0]["writeState"] == "occupied")
        .await?;
    ensure!(
        b.call(json!({"type":"send","sessionId":blocked,"text":"未发送"}))
            .await
            .is_err()
    );
    ensure!(entries(&b.watch(blocked, 1).await?).is_empty());
    assert_eq!(b.request("drafts", V::Null).await?[0][2], "未发送");
    ensure!(
        !b.events[0]["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == cursor)
    );
    ensure!(entries(&b.watch(&cursor, 2).await?).is_empty());
    ensure!(
        b.call(json!({"type":"check","sessionId":cursor}))
            .await
            .is_err()
    );
    ensure!(
        b.call(json!({"type":"send","sessionId":cursor,"text":"blocked"}))
            .await
            .is_err()
    );
    ensure!(Store::open(root)?.any(&cursor).await?);
    Ok(())
}

#[tokio::test]
#[ignore = "requires isolated LAN test hosts and the Linux automation binary"]
async fn lan() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let run = uuid::Uuid::new_v4().simple().to_string();
    // This ignored test runs alone in its own process; no endpoint uses the production home.
    unsafe {
        std::env::set_var("TEDR_TEST_RUN", &run);
    }
    let targets = [
        Target {
            id: "ubuntu26".into(),
            alias: "ubuntu26".into(),
            address: "192.168.5.121".parse()?,
        },
        Target {
            id: "5.180".into(),
            alias: "180ubuntu".into(),
            address: "192.168.5.180".parse()?,
        },
    ];
    eprintln!("isolated LAN run: {run}");
    let db = Store::open(root)?;
    for t in &targets {
        db.put("machines", &t.id, &serde_json::to_value(t)?).await?;
    }
    drop(db);
    let result=async{
        let mut b=Backend::launch(root).await?;
        let ready=timeout(Duration::from_secs(45),async{
            loop{
                if b.events.iter().any(|v|v["machines"].as_array().is_some_and(|m|m.len()==3&&m.iter().all(|row|row["online"]==true))){break;}
                if let Ok(msg)=b.read().await{b.events.push(msg);}else{sleep(Duration::from_millis(200)).await;}
            }
        }).await;ensure!(ready.is_ok(),"both hosts did not come online");
        let mut samples=vec![];
        for (i,machine) in ["local","ubuntu26","5.180"].into_iter().enumerate(){
            let path=if i==0{root.to_string_lossy().into_owned()}else{format!("/tmp/tedr-rs-{run}")};let sub=i as u64+1;
            let idle=b.request("control",json!({"machineId":machine,"type":"stats"})).await?;
            let mut ping=vec![];
            for _ in 0..10{let start=Instant::now();let probe=b.request("control",json!({"machineId":machine,"type":"probe"})).await?;ensure!(probe["ok"]==true);ping.push(start.elapsed().as_micros());}
            let project=b.request("control",json!({"machineId":machine,"type":"project","op":"add","cwd":path})).await?;
            ensure!(project["ok"]==true,"project {project}");
            b.request("control",json!({"machineId":machine,"type":"models","provider":"codex","cwd":path})).await?;
            b.wait(|v|v["catalogs"].as_array().is_some_and(|rows|rows.iter().any(|r|r["machine"]==machine&&r["models"][0]["id"]=="fixture"))).await?;
            let reply=b.request("control",json!({"machineId":machine,"type":"run","argv":["codex","--model","fixture","你好"],"requestId":uuid::Uuid::new_v4().to_string(),"cwd":path})).await?;
            ensure!(reply["ok"]==true,"run {reply}");let session=&reply["sessionId"];
            ensure!(session.as_str().is_some_and(|s|s.starts_with(&format!("{machine}:codex:"))));
            b.send(json!({"method":"watch","sub":sub,"data":{"machineId":machine,"sessionId":session}})).await?;
            b.wait(|v|has(v,sub,"模拟回复")).await?;
            let measured=b.wait(|v|v["sessions"].as_array().is_some_and(|rows|rows.iter().any(|s|s["id"]==*session&&s["spawnUs"].is_array()))).await?;
            let metrics=measured["sessions"].as_array().unwrap().iter().find(|s|s["id"]==*session).unwrap();
            let mut timings=vec![];
            for j in 0..10{
                let msg=format!("{machine} 消息 {j}");let start=Instant::now();
                let r=b.request("control",json!({"machineId":machine,"type":"send","sessionId":session,"text":msg,"requestId":uuid::Uuid::new_v4().to_string()})).await?;
                ensure!(r["ok"]==true,"send {r}");
                b.wait(|v|has(v,sub,&format!("模拟回复 42：{msg}"))).await?;timings.push(start.elapsed().as_micros());
            }
            b.request("control",json!({"machineId":machine,"type":"models","provider":"pi","cwd":path})).await?;
            b.wait(|v|v["catalogs"].as_array().is_some_and(|rows|rows.iter().any(|r|r["machine"]==machine&&r["models"][0]["id"]=="fixture/deepseek-test"))).await?;
            let pi=b.request("control",json!({"machineId":machine,"type":"run","argv":["pi","--model","fixture/deepseek-test","Pi 中文"],"thinking":"high","requestId":uuid::Uuid::new_v4().to_string(),"cwd":path})).await?;
            ensure!(pi["ok"]==true,"Pi {pi}");
            b.send(json!({"method":"watch","sub":sub+10,"data":{"machineId":machine,"sessionId":pi["sessionId"]}})).await?;
            b.wait(|v|has(v,sub+10,"模拟回复")).await?;
            let stats=json!({"machineId":machine,"type":"stats"});let loaded=b.request("control",stats.clone()).await?;
            sleep(Duration::from_secs(1)).await;let after=b.request("control",stats).await?;
            let mut uploads=vec![];
            use sha2::{Digest,Sha256};
            for size in [1,10]{
                let expected=format!("{:x}",Sha256::digest(vec![72;size<<20]));
                let mut rounds=Vec::new();
                for _ in 0..10 {
                let start=Instant::now();
                ensure!(b.request("begin",json!({"machineId":machine,"name":"test.bin","size":size<<20})).await?==true);
                let packet=wire::encode(1,wire::DATA,&vec![72;32768]);
                for _ in 0..size*32{b.s.write_all(&packet).await?;}
                let receipt=b.request("commit",V::Null).await?;let ms=start.elapsed().as_secs_f64()*1000.;
                ensure!(receipt.as_str().is_some_and(|s|s.starts_with(&path)),"attachment not on target");
                let hash=b.request("control",json!({"machineId":machine,"type":"digest","path":receipt})).await?;
                ensure!(hash==expected,"digest mismatch");rounds.push(ms);
                }
                uploads.push(rounds);
            }
            let record=json!({"machine":machine,"idle":idle,"loaded":loaded,"after1s":after,"spawnUs":metrics["spawnUs"],"initUs":metrics["initUs"],"pingUs":ping,"responseUs":timings,"uploadsMs":uploads});
            eprintln!("{record}");samples.push(record);
        }
        let output=Path::new(env!("CARGO_MANIFEST_DIR")).join("../.test-artifacts/rust-ui");std::fs::create_dir_all(&output)?;
        std::fs::write(output.join("lan.json"),serde_json::to_vec_pretty(&samples)?)?;
        Ok::<_,anyhow::Error>(())
    }.await;
    let cleanup = tokio::join!(targets[0].cleanup_test(), targets[1].cleanup_test());
    cleanup.0?;
    cleanup.1?;
    result
}

#[tokio::test]
async fn native_sessions_and_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut b = Backend::launch(root).await?;
    let add = json!({"type":"project","op":"add","cwd":root,"name":"测试"});
    b.call(add.clone()).await?;
    b.call(add).await?;
    let mut sessions = vec![];
    for (i, (agent, model)) in [
        ("codex", "fixture"),
        ("pi", "fixture/deepseek-test"),
        ("cursor", "fixture"),
    ]
    .into_iter()
    .enumerate()
    {
        let sub = i as u64 + 1;
        b.call(json!({"type":"models","provider":agent,"cwd":root}))
            .await?;
        b.wait(|v| {
            v["catalogs"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|r| r["agent"] == agent && r["models"][0]["id"] == model)
            })
        })
        .await?;
        b.call(json!({"type":"models","provider":agent,"model":model}))
            .await?;
        let start = Instant::now();
        let reply = b
            .call(json!({"type":"run","argv":[agent,"--model",model,"你好"],"cwd":root}))
            .await?;
        let id = reply["sessionId"].as_str().unwrap().to_owned();
        eprintln!("{agent} created {:?}", start.elapsed());
        let first = b.watch(&id, sub).await?;
        if !has(&first, sub, "模拟回复") {
            b.wait(|v| has(v, sub, "模拟回复")).await?;
        }
        // A visible reply can precede settlement (Pi still has to confirm idle).
        recovery::idle(&mut b, &id).await?;
        let refused=b.request("control",json!({"type":"send","machineId":"local","sessionId":id,"requestId":"rejected-message","text":"reject"})).await?;
        ensure!(
            refused["ok"] == false && refused["error"] == "rejected",
            "{agent} rejection: {refused}"
        );
        ensure!(!has(&b.watch(&id, sub + 100).await?, sub + 100, "reject"));
        if agent != "cursor" {
            b.call(json!({"type":"setting","op":"set_thinking","value":"high","sessionId":id}))
                .await?;
        }
        for n in 0..3 {
            let msg = format!("中文对话 {n}");
            b.call(json!({"type":"send","text":msg,"sessionId":id}))
                .await?;
            b.wait(|v| has(v, sub, &format!("模拟回复 42：{msg}")))
                .await?;
            recovery::idle(&mut b, &id).await?;
        }
        if agent == "codex" {
            b.call(json!({"type":"send","text":"hold","sessionId":id}))
                .await?;
            let queued = b
                .call(json!({"type":"send","text":"queued","sessionId":id}))
                .await?;
            assert_eq!(queued["delivery"], "queued");
            b.call(json!({"type":"interrupt","sessionId":id})).await?;
            b.wait(|v| v["sessions"][0]["actions"][0][0] == "resume")
                .await?;
            b.call(json!({"type":"choose","choice":"resume","sessionId":id}))
                .await?;
            b.wait(|v| has(v, sub, "模拟回复 42：queued")).await?;
            b.call(json!({"type":"send","text":"approval","sessionId":id}))
                .await?;
            let ask = b.wait(|v| v["sessions"][0]["status"] == "blocked").await?;
            b.call(json!({"type":"choose","choice":ask["sessions"][0]["actions"][1][0],"sessionId":id})).await?;
            b.call(json!({"type":"send","text":"question","sessionId":id}))
                .await?;
            let questions = b
                .wait(|v| v["sessions"][0]["questionnaire"]["questions"][2]["id"] == "note")
                .await?;
            let token = &questions["sessions"][0]["questionnaire"]["id"];
            let mut answer = json!({"type":"answer","sessionId":id,"askId":token,"answers":{"q":["main"],"tests":["单元","窗口"],"note":["本地验证"]}});
            answer["answers"]["extra"] = json!(["unexpected"]);
            ensure!(b.call(answer.clone()).await.is_err());
            answer["answers"].as_object_mut().unwrap().remove("extra");
            b.call(answer.clone()).await?;
            b.wait(|v| has(v, sub, "已收到三项回答")).await?;
            ensure!(b.call(answer).await.is_err());
            b.call(json!({"type":"send","text":"rich","sessionId":id}))
                .await?;
            b.wait(|v| entries(v).iter().any(|e| e["kind"] == "diff"))
                .await?;
        }
        sessions.push(id);
    }
    b.request("drafts", json!(["local", sessions[0], "草稿"]))
        .await?;
    sleep(Duration::from_millis(100)).await;
    drop(b);
    let mut b = Backend::launch(root).await?;
    assert_eq!(b.events[0]["projects"].as_array().unwrap().len(), 1);
    assert_eq!(b.request("drafts", V::Null).await?[0][2], "草稿");
    for (i, id) in sessions.iter().enumerate() {
        let sub = 10 + i as u64;
        eprintln!("resume {}", id.split(':').nth(1).unwrap());
        assert!(has(&b.watch(id, sub).await?, sub, "中文对话 2"));
        b.call(json!({"type":"check","sessionId":id})).await?;
        b.call(json!({"type":"send","sessionId":id,"text":"重启"}))
            .await?;
        b.wait(|v| has(v, sub, "模拟回复 42：重启")).await?;
    }
    Ok(())
}
