#![cfg(not(feature = "automation"))]
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tedr_core::{providers::Agent, runtime::Core, storage::Store};
use tokio::time::{sleep, timeout};

#[test]
#[ignore = "real Agent, requires explicit authorization and model usage"]
fn real_send() -> Result<()> {
    let kind = std::env::var("TEDR_REAL_AGENT")?;
    ensure!(matches!(kind.as_str(), "codex" | "cursor" | "pi"));
    let root = tempfile::Builder::new()
        .prefix("tedr-agent-test-")
        .tempdir()?;
    let cwd = tempfile::tempdir_in(root.path())?;
    let runtime = || {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
    };
    let model=runtime()?.block_on(async {
    let start=Instant::now();
    let (agent,mut ev)=timeout(Duration::from_secs(55),Agent::start_session(&kind,cwd.path(),None)).await??;
    eprintln!("{kind} startup {:?}, spawn us {:?}",start.elapsed(),agent.pipe.spawn_us);
    tokio::spawn(async move {while ev.recv().await.is_some(){}});
    let models=match Agent::models(&kind,&agent.pipe).await {
        Ok(models)=>models,
        Err(e) if kind=="cursor" => {
            let id=std::env::var("TEDR_TEST_MODEL").map_err(|_|e)?;
            eprintln!("cursor catalog unavailable; using previously verified model");
            vec![tedr_protocol::Model{id:id.clone(),name:id,reasoning:vec![]}]
        },
        Err(e)=>return Err(e),
    };
    drop(agent);
    let fallback=std::env::var("TEDR_TEST_MODEL").unwrap_or_default();
    let model=models.iter().find(|m|m.id.ends_with("deepseek-v4.1-flash-1214"))
        .or_else(||models.iter().find(|m|m.id.to_lowercase().contains("deepseek")))
        .or_else(||models.iter().find(|m|m.id==fallback || (kind=="cursor" && m.id=="auto")))
        .ok_or_else(||anyhow!("no authorized model in {} entries",models.len()))?.id.clone();
    eprintln!("{kind} deepseek={} catalog {:?}",model.to_lowercase().contains("deepseek"),start.elapsed());
    let db=Store::open(root.path())?;
    db.put("catalogs",&kind,&json!({"machine":"local","agent":kind,"models":models,"verified":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis()})).await?;
    Ok::<_,anyhow::Error>(model)
    })?;
    let mut id = Value::Null;
    for rounds in [1..=2, 3..=3] {
        runtime()?.block_on(async {
            let db = Store::open(root.path())?;
            let core = Core::start(root.path().into(), root.path().into()).await?;
            for round in rounds {
                if round > 1 {
                    let at = Instant::now();
                    core.control(json!({"type":"check","machineId":"local","sessionId":id}))
                        .await?;
                    eprintln!("{kind} round {round} restore {:?}", at.elapsed());
                }
                let token = format!("OK{}", round);
                let text = format!("Do not use tools or access files. Reply with exactly {token}");
                let mut action = if round == 1 {
                    json!({"type":"run","argv":[kind,"--model",model,text],"cwd":cwd.path()})
                } else {
                    json!({"type":"send","sessionId":id,"text":text})
                };
                action["machineId"] = json!("local");
                action["requestId"] = json!(uuid::Uuid::new_v4().to_string());
                let at = Instant::now();
                let mut events = core.tx.subscribe();
                let result = timeout(Duration::from_secs(90), core.control(action)).await??;
                ensure!(result["ok"] == true);
                if round == 1 {
                    id = result["sessionId"].clone();
                }
                let key = id.as_str().unwrap();
                eprintln!("{kind} round {round} ack {:?}", at.elapsed());
                let mut first = None;
                loop {
                    while let Ok(event) = events.try_recv() {
                        if event["sessionId"] == id
                            && event["data"]["entries"].as_array().is_some_and(|es| {
                                es.iter().any(|e| {
                                    e["kind"] == "assistant"
                                        && e["text"].as_str().is_some_and(|s| {
                                            !s.is_empty() && s.trim() != format!("OK{}", round - 1)
                                        })
                                })
                            })
                        {
                            first.get_or_insert(at.elapsed());
                        }
                    }
                    let (rows, _, _) = db.page(key, i64::MAX).await?;
                    ensure!(
                        !rows.iter().any(|e| matches!(
                            e["kind"].as_str(),
                            Some("tool" | "approval" | "error")
                        )),
                        "tool/approval/error during round {round}"
                    );
                    let answers = rows
                        .iter()
                        .filter(|e| e["kind"] == "assistant")
                        .collect::<Vec<_>>();
                    if answers.len() >= round
                        && core.snapshot()["sessions"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|s| s["id"] == id && s["status"] == "idle")
                    {
                        eprintln!(
                            "round {round}: {:?}",
                            rows.iter()
                                .map(|r| (
                                    r["kind"].as_str(),
                                    r["text"].as_str().map(|s| (s.len(), s.trim() == token))
                                ))
                                .collect::<Vec<_>>()
                        );
                        ensure!(
                            answers.len() == round
                                && answers.last().unwrap()["text"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .trim()
                                    == token,
                            "unexpected answer {round}"
                        );
                        ensure!(
                            rows.iter().filter(|r| r["kind"] == "user").count() == round,
                            "user count mismatch"
                        );
                        eprintln!(
                            "{kind} round {round} first {first:?} persisted {:?}",
                            at.elapsed()
                        );
                        break;
                    }
                    ensure!(at.elapsed() < Duration::from_secs(90), "reply timeout");
                    sleep(Duration::from_millis(50)).await;
                }
            }
            Ok::<_, anyhow::Error>(())
        })?;
    }
    Ok(())
}
