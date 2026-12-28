//! Adapted from Orca bab3c9a4 journal-pi-active-branch.ts, MIT, Lovecast Inc.
//! Index offsets rather than keeping tool outputs and images in memory.
use super::*;
#[cfg(test)]
use std::io::Write;

impl Reader {
    pub(super) fn pi_file(&mut self, file: &mut fs::File) -> Result<()> {
        let mut file = BufReader::new(file);
        let mut line = Vec::new();
        loop {
            let mut offset = self.mark.offset;
            file.seek(SeekFrom::Start(offset))?;
            let mut index = HashMap::new();
            let mut compactions = HashMap::new();
            let mut leaf = self.mark.pi_leaf.clone();
            let mut switched = false;
            let mut continued = self.mark.offset != 0 && !self.mark.turn.is_empty();
            // Orca rpc-history-import.ts: completedPiHistory. Keep the first
            // unfinished record's cursor so later appends replay the entire turn.
            let mut pending = None;
            loop {
                line.clear();
                let n = file.read_until(b'\n', &mut line)?;
                if line.last() != Some(&b'\n') {
                    break;
                }
                let at = offset;
                offset += n as u64;
                let Some(v) = record_line(&line, at)? else {
                    continue;
                };
                let file_index = self.mark.pi_index;
                self.mark.pi_index += 1;
                if v["type"] == "session" {
                    self.mark.pi_tree = v["version"].as_u64().unwrap_or(1) >= 2;
                    continue;
                }
                let legacy = !self.mark.pi_tree && v.get("parentId").is_none();
                let stamp = (v["message"]["role"] == "user")
                    .then(|| v["message"]["timestamp"].as_u64())
                    .flatten();
                let fallback = format!("#{file_index}");
                let id = if legacy {
                    fallback.as_str()
                } else {
                    v["id"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                        .ok_or_else(|| anyhow::anyhow!("Pi 记录缺少分支 ID"))?
                };
                let parent = if legacy {
                    leaf.clone()
                } else {
                    match v.get("parentId") {
                        Some(V::Null) => None,
                        Some(V::String(s)) => Some(s.clone()),
                        _ => anyhow::bail!("Pi 分支父节点无效"),
                    }
                };
                if v["type"] == "compaction" {
                    let kept = if legacy {
                        v["firstKeptEntryIndex"].as_u64().map(|n| format!("#{n}"))
                    } else {
                        v["firstKeptEntryId"].as_str().map(str::to_owned)
                    };
                    compactions.insert(id.to_owned(), kept);
                }
                // A retry can replace a terminal error already committed with the opener.
                let message = &v["message"];
                if message["role"] == "user" {
                    continued = false;
                }
                if self.mark.offset != 0
                    && (parent != leaf
                        || !compactions.is_empty()
                        || continued
                            && message["role"] == "assistant"
                            && message["stopReason"].is_string()
                            && message["stopReason"] != "toolUse")
                {
                    switched = true;
                    break;
                }
                if self.mark.offset != 0 && !legacy && v["type"] == "message" {
                    match text(&message["role"]) {
                        "user" | "toolResult" => {
                            pending.get_or_insert_with(|| (at, file_index, leaf.clone()));
                        }
                        "assistant" => match message["stopReason"].as_str() {
                            None | Some("toolUse") => {
                                pending.get_or_insert_with(|| (at, file_index, leaf.clone()));
                            }
                            Some(_) => pending = None,
                        },
                        _ => {}
                    }
                }
                anyhow::ensure!(
                    index.insert(id.to_owned(), (parent, at, stamp)).is_none(),
                    "Pi 分支 ID 重复"
                );
                leaf = Some(id.to_owned());
            }
            if switched {
                self.mark.rebuild();
                self.rows.clear();
                self.replace = true;
                continue;
            }
            if let Some((at, file_index, complete_leaf)) = pending {
                offset = at;
                self.mark.pi_index = file_index;
                leaf = complete_leaf;
            }
            let mut current = leaf.clone();
            let mut branch = Vec::new();
            while current != self.mark.pi_leaf {
                let Some(id) = current else { break };
                let Some((parent, at, stamp)) = index.remove(&id) else {
                    anyhow::bail!("Pi 分支存在循环或缺失父节点");
                };
                branch.push((id, at, stamp));
                current = parent;
            }
            branch.reverse();
            if let Some(pos) = branch
                .iter()
                .rposition(|(id, ..)| compactions.contains_key(id))
            {
                let kept = compactions[&branch[pos].0]
                    .as_ref()
                    .and_then(|key| branch[..pos].iter().position(|(id, ..)| id == key))
                    .unwrap_or(pos);
                branch[kept..=pos].rotate_right(1);
                branch.drain(..kept);
            }
            let mut stamps = HashMap::new();
            for ts in branch.iter().filter_map(|entry| entry.2) {
                *stamps.entry(ts).or_insert(0) += 1;
            }
            let mut opener = None::<usize>;
            let mut failure = None::<usize>;
            let mut startup = self.mark.pi_leaf.is_none() && self.mark.offset == 0;
            for (id, at, stamp) in branch {
                file.seek(SeekFrom::Start(at))?;
                line.clear();
                file.read_until(b'\n', &mut line)?;
                let v = serde_json::from_slice::<V>(&line)?;
                anyhow::ensure!(
                    id.starts_with('#') || v["id"] == id,
                    "读取期间 Pi 文件已更改"
                );
                // The first RPC receipt precedes Pi's startup metadata and has no parent.
                let first_input = startup && v["message"]["role"] == "user";
                startup &= matches!(text(&v["type"]), "model_change" | "thinking_level_change")
                    || (v["type"] == "message" && v["message"]["role"] == "system");
                let receipt = stamp.and_then(|ts| match v["parentId"].as_str() {
                    Some(_) if first_input && stamps[&ts] == 1 => {
                        let bare = format!("pi:{ts}");
                        if self
                            .mark
                            .sent
                            .iter()
                            .filter(|s| s.turn.is_none() && s.receipt.as_ref() == Some(&bare))
                            .count()
                            == 1
                        {
                            Some(bare)
                        } else {
                            Some(format!("pi:{ts}:{}", text(&v["parentId"])))
                        }
                    }
                    Some(parent) => Some(format!("pi:{ts}:{parent}")),
                    None if stamps[&ts] == 1 => Some(format!("pi:{ts}")),
                    None => None,
                });
                let m = &v["message"];
                let mut args = V::Null;
                match text(&m["role"]) {
                    "user" => {
                        self.mark.pi_files.clear();
                        // Pi creates the parent of a steer after submission. Bind its
                        // receipt only on the active branch of the confirmed opener.
                        if let Some(ts) = stamp.filter(|ts| stamps[ts] == 1)
                            && let Some(owner) = &self.mark.pi_owner
                        {
                            let bare = format!("pi:{ts}");
                            let wake = self
                                .mark
                                .pi_notify
                                .as_deref()
                                .is_some_and(|notify| v["parentId"] == notify);
                            let mut claims = self.mark.sent.iter_mut().filter(|s| {
                                s.turn.as_ref() == Some(owner)
                                    && s.receipt.as_ref() == Some(&bare)
                                    && (!s.id.starts_with("run:") || wake)
                            });
                            if let Some(claim) = claims.next()
                                && claims.next().is_none()
                            {
                                if !claim.id.starts_with("run:") {
                                    self.mark
                                        .linked
                                        .insert(format!("pi:steer:{}", claim.id), owner.clone());
                                }
                                claim.turn = None;
                                claim.receipt.clone_from(&receipt);
                            }
                        }
                        self.mark.own = false;
                    }
                    "assistant" => {
                        for block in items(&m["content"]) {
                            if block["type"] == "toolCall"
                                && matches!(text(&block["name"]), "write" | "edit")
                                && let Some(call) = block["id"].as_str()
                            {
                                self.mark.pi_files.insert(call.to_owned(), at);
                            }
                        }
                    }
                    "toolResult" => {
                        let call = text(&m["toolCallId"]);
                        if let Some(pos) = self.mark.pi_files.remove(call)
                            && m["isError"] != true
                        {
                            file.seek(SeekFrom::Start(pos))?;
                            line.clear();
                            file.read_until(b'\n', &mut line)?;
                            let mut source = serde_json::from_slice::<V>(&line)?;
                            if let Some(block) = source["message"]["content"]
                                .as_array_mut()
                                .and_then(|blocks| {
                                    blocks.iter_mut().find(|b| {
                                        b["type"] == "toolCall"
                                            && b["id"] == call
                                            && b["name"] == m["toolName"]
                                    })
                                })
                            {
                                args = block["arguments"].take();
                            }
                        }
                    }
                    _ => {}
                }
                let before = self.rows.len();
                self.pi(format!("native:pi:{id}"), &v, &args, receipt.as_deref());
                if m["role"] == "user" {
                    let linked = self
                        .mark
                        .linked
                        .get(&self.mark.link_key(None, receipt.as_deref()));
                    self.mark.pi_owner = linked.map(|id| {
                        self.mark
                            .linked
                            .get(&format!("pi:steer:{id}"))
                            .unwrap_or(id)
                            .clone()
                    });
                    self.mark.pi_notify = None;
                    opener = (self.rows.len() > before).then_some(before);
                    failure = None;
                } else if v["type"] == "custom_message"
                    && v["customType"] == "subagent-notify"
                    && self.mark.own
                {
                    self.mark.pi_notify = Some(id);
                } else if m["role"] == "assistant" && !self.mark.own {
                    let status = match text(&m["stopReason"]) {
                        "error" => "failed",
                        "aborted" => "interrupted",
                        "stop" | "length" => "completed",
                        _ => continue,
                    };
                    if let Some(i) = failure.take() {
                        self.rows.remove(i);
                    }
                    if let Some(i) = opener {
                        self.rows[i]["turn"]["status"] = json!(status);
                    }
                    if let Some(error) = crate::providers::pi::assistant_error(m) {
                        failure = Some(self.rows.len());
                        self.say(format!("native:pi:{id}:error"), "error", error);
                    } else if status == "interrupted" && opener.is_none() {
                        self.say(format!("native:pi:{id}:aborted"), "notice", "已中断".into());
                    }
                }
            }
            self.mark.pi_leaf = leaf;
            self.mark.offset = offset;
            return Ok(());
        }
    }
}

#[test]
fn pi_initial_system_prefix_keeps_first_receipt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("initial.jsonl");
    let mut out = fs::File::create(&path)?;
    for row in [
        json!({"type":"session","version":3}),
        json!({"type":"model_change","id":"m","parentId":null}),
        json!({"type":"thinking_level_change","id":"t","parentId":"m"}),
        json!({"type":"message","id":"s","parentId":"t","message":{"role":"system"}}),
        json!({"type":"message","id":"u","parentId":"s","message":{"role":"user","timestamp":42,"content":"same"}}),
        json!({"type":"message","id":"v","parentId":"u","message":{"role":"user","timestamp":43,"content":"same"}}),
    ] {
        writeln!(out, "{row}")?;
    }
    let mut mark = Mark::default();
    mark.sent("first", None);
    mark.confirm("first", "pi:42".into());
    let news = read(&path, "pi", Some(mark))?;
    assert!(news.mark.sent.is_empty());
    assert_eq!(news.rows.len(), 1);
    Ok(())
}

#[test]
fn pi_joined_receipts_keep_the_opener_across_batches() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("joined.jsonl");
    let mut out = fs::File::create(&path)?;
    writeln!(out, "{}", json!({"type":"session","version":3}))?;
    let mut mark = Mark::default();
    for (id, parent, ts) in [
        ("q", None, 1),
        ("first", Some("q"), 2),
        ("second", Some("first"), 3),
    ] {
        mark.sent(id, parent.map(|_| "q"));
        mark.confirm(id, format!("pi:{ts}"));
        writeln!(
            out,
            "{}",
            json!({"type":"message","id":id,"parentId":parent,"message":{"role":"user","content":"same","timestamp":ts}})
        )?;
    }
    let news = read(&path, "pi", Some(mark))?;
    assert!(news.rows.is_empty(), "{:?}", news.rows);
    let mut mark = news.mark;
    mark.sent("third", Some("q"));
    mark.confirm("third", "pi:4".into());
    writeln!(
        out,
        "{}",
        json!({"type":"message","id":"third","parentId":"second","message":{"role":"user","content":"same","timestamp":4}})
    )?;
    writeln!(
        out,
        "{}",
        json!({"type":"message","id":"reply","parentId":"third","message":{"role":"assistant","content":"ok","stopReason":"stop"}})
    )?;
    let news = read(&path, "pi", Some(mark))?;
    assert!(news.rows.is_empty() && news.mark.sent.is_empty());
    Ok(())
}

#[test]
fn pi_unanchored_wake_does_not_claim_external_input() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("external.jsonl");
    let mut out = fs::File::create(&path)?;
    writeln!(out, "{}", json!({"type":"session","version":3}))?;
    writeln!(
        out,
        "{}",
        json!({"type":"message","id":"u","parentId":null,"message":{"role":"user","timestamp":8,"content":"wake"}})
    )?;
    writeln!(
        out,
        "{}",
        json!({"type":"message","id":"a","parentId":"u","message":{"role":"assistant","content":"resumed","stopReason":"stop"}})
    )?;
    let mut mark = Mark::default();
    mark.sent("run:late", Some("missing"));
    mark.confirm("run:late", "pi:8".into());
    let news = read(&path, "pi", Some(mark))?;
    assert!(news.mark.unmatched);
    assert_eq!(news.rows.len(), 2);
    assert_eq!(news.rows[0]["text"], "wake");
    assert_eq!(news.rows[1]["text"], "resumed");
    let again = read(&path, "pi", Some(news.mark))?;
    assert!(again.mark.unmatched && again.rows.is_empty());
    Ok(())
}

#[test]
fn pi_wake_requires_the_confirmed_notification_parent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("wake.jsonl");
    let mut out = fs::File::create(&path)?;
    let mut mark = Mark::default();
    mark.sent("local", None);
    mark.confirm("local", "pi:1".into());
    mark.sent("run:later", Some("local"));
    mark.confirm("run:later", "pi:8".into());
    writeln!(out, "{}", json!({"type":"session","version":3}))?;
    writeln!(
        out,
        "{}",
        json!({"type":"message","id":"q","parentId":null,"message":{"role":"user","content":"request","timestamp":1}})
    )?;
    writeln!(
        out,
        "{}",
        json!({"type":"custom_message","id":"n","parentId":"q","customType":"subagent-notify","display":true,"content":"done"})
    )?;
    let news = read(&path, "pi", Some(mark))?;
    assert!(news.rows.is_empty());
    let mut mark = news.mark;
    for (id, parent, own) in [
        ("wake", "n", true),
        ("external", "q", false),
        ("wake2", "n", false),
    ] {
        writeln!(
            out,
            "{}",
            json!({"type":"message","id":id,"parentId":parent,"message":{"role":"user","content":"same","timestamp":8}})
        )?;
        writeln!(
            out,
            "{}",
            json!({"type":"message","id":format!("answer{id}"),"parentId":id,"message":{"role":"assistant","content":"same answer","stopReason":"stop"}})
        )?;
        let news = read(&path, "pi", Some(mark))?;
        assert_eq!(news.rows.len(), if own { 0 } else { 2 }, "{id}");
        mark = news.mark;
    }
    Ok(())
}

#[test]
fn pi_write_reopens_original_arguments_after_checkpoint() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("write.jsonl");
    let body = "x".repeat(OUTPUT + 1);
    let call = json!({"type":"toolCall","id":"w","name":"write","arguments":{"path":"b.rs","content":body}});
    let start = json!({"type":"message","message":{"role":"assistant","content":[call]}});
    let end = json!({"type":"message","message":{"role":"toolResult","toolCallId":"w","toolName":"write"}});
    fs::write(&path, format!("{start}\n"))?;
    let first = read(&path, "pi", None)?;
    let checkpoint = json!(first.mark);
    assert_eq!(checkpoint["pi_files"]["w"], 0);
    assert!(!checkpoint.to_string().contains(&body));
    fs::write(&path, format!("{start}\n{end}\n"))?;
    let next = read(&path, "pi", serde_json::from_value(checkpoint)?)?;
    assert!(next.mark.pi_files.is_empty());
    assert_eq!(next.rows.len(), 1);
    assert_eq!(next.rows[0]["kind"], "diff");
    assert!(text(&next.rows[0]["text"]).contains(&body));
    assert_eq!(next.rows, read(&path, "pi", None)?.rows[1..]);
    Ok(())
}

#[test]
fn pi_blocks_keep_attachments_and_hide_extension_state() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("blocks.jsonl");
    let cases = [
        json!({"role":"system","content":"PRIVATE"}),
        json!({"role":"user","content":[{"type":"text","text":"inspect"},{"type":"image","mimeType":"image/png","data":"iVBORw0KGgo="}]}),
        json!({"role":"fileMention","files":[{"path":"src/a.rs","content":"PRIVATE"}]}),
        json!({"role":"custom","display":false,"content":"PRIVATE"}),
        json!({"role":"custom","customType":"subagent-notify","display":true,"content":"Background subagent finished: review complete, no issues."}),
        json!({"role":"bashExecution","command":" ls ","exitCode":2,"output":"  failed"}),
        json!({"role":"assistant","content":[{"type":"thinking","redacted":true,"thinking":"PRIVATE"}]}),
        json!({"role":"assistant","stopReason":"aborted","content":[]}),
    ];
    fs::write(
        &path,
        cases
            .iter()
            .map(|m| format!("{}\n", json!({"type":"message","message":m})))
            .collect::<String>(),
    )?;
    let rows = read(&path, "pi", None)?.rows;
    assert_eq!(
        rows.iter().map(|r| text(&r["kind"])).collect::<Vec<_>>(),
        ["user", "image", "attachment", "notice", "tool", "result"]
    );
    let entries = rows
        .iter()
        .cloned()
        .map(serde_json::from_value::<tedr_protocol::timeline::Entry>)
        .collect::<serde_json::Result<Vec<_>>>()?;
    let folds = tedr_protocol::timeline::project_turns(0, entries.len(), |i| &entries[i]);
    assert_eq!(folds[0].notice, Some("已中断"));
    assert_eq!(rows[2]["text"], "@src/a.rs");
    assert_eq!(
        rows[3]["text"],
        "Background subagent finished: review complete, no issues."
    );
    assert_eq!(rows[3]["turn"]["id"], rows[0]["turn"]["id"]);
    assert_eq!(rows[4]["status"], "failed");
    assert_eq!(rows[4]["text"], " ls ");
    assert_eq!(rows[5]["text"], "  failed");
    assert!(!json!(rows).to_string().contains("PRIVATE"));
    Ok(())
}
#[test]
fn pi_retry_only_replaces_failure_at_settlement() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("retry.jsonl");
    let mut lines = vec![
        json!({"type":"session","version":3}),
        json!({"type":"message","id":"u","parentId":null,"message":{"role":"user","content":"try"}}),
        json!({"type":"message","id":"a","parentId":"u","message":{"role":"assistant","stopReason":"error","errorMessage":"timeout"}}),
    ];
    let write = |records: &[V]| {
        fs::write(
            &path,
            records.iter().map(|r| format!("{r}\n")).collect::<String>(),
        )
    };
    write(&lines)?;
    let initial = read(&path, "pi", None)?;
    lines.push(json!({"type":"message","id":"b","parentId":"a","message":{"role":"assistant","stopReason":"toolUse","content":"retrying"}}));
    write(&lines)?;
    let pending = read(&path, "pi", Some(initial.mark))?;
    assert!(pending.rows.is_empty());
    let full = read(&path, "pi", None)?;
    assert_eq!(full.rows[0]["turn"]["status"], "failed");
    assert_eq!(full.rows[1]["text"], "timeout");
    lines.push(json!({"type":"message","id":"c","parentId":"b","message":{"role":"assistant","stopReason":"stop","content":"done"}}));
    write(&lines)?;
    let final_rows = read(&path, "pi", Some(pending.mark))?;
    assert!(final_rows.replace);
    assert_eq!(final_rows.rows, read(&path, "pi", None)?.rows);
    assert_eq!(final_rows.rows[0]["turn"]["status"], "completed");
    assert!(final_rows.rows.iter().all(|r| r["kind"] != "error"));
    Ok(())
}
#[test]
fn external_tail_waits_for_terminal_assistant() -> Result<()> {
    use std::io::Write;
    let root = tempfile::tempdir()?;
    let path = root.path().join("adopted.jsonl");
    let mut file = fs::File::create(&path)?;
    let msg = |id, parent: Option<&str>, role, stop: Option<&str>| json!({"id":id,"parentId":parent,"type":"message","message":{"role":role,"content":id,"stopReason":stop}});
    writeln!(file, "{}", msg("a0", None, "assistant", Some("stop")))?;
    let seed = read(&path, "pi", None)?;
    writeln!(file, "{}", msg("u1", Some("a0"), "user", None))?;
    writeln!(file, "{}", msg("a1", Some("u1"), "assistant", Some("stop")))?;
    writeln!(file, "{}", msg("u2", Some("a1"), "user", None))?;
    let first = read(&path, "pi", Some(seed.mark))?;
    assert_eq!(
        first
            .rows
            .iter()
            .map(|r| text(&r["text"]))
            .collect::<Vec<_>>(),
        ["u1", "a1"]
    );
    assert_eq!(first.mark.pi_leaf.as_deref(), Some("a1"));
    writeln!(
        file,
        "{}",
        msg("tool", Some("u2"), "assistant", Some("toolUse"))
    )?;
    let held = read(&path, "pi", Some(first.mark))?;
    assert!(held.rows.is_empty());
    writeln!(
        file,
        "{}",
        msg("a2", Some("tool"), "assistant", Some("stop"))
    )?;
    let last = read(&path, "pi", Some(held.mark))?;
    assert_eq!(
        last.rows
            .iter()
            .map(|r| text(&r["text"]))
            .collect::<Vec<_>>(),
        ["u2", "tool", "a2"]
    );
    assert_eq!(last.mark.pi_leaf.as_deref(), Some("a2"));
    Ok(())
}
#[test]
fn compaction_precedes_kept_messages() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.jsonl");
    for version in [1, 3] {
        let mut lines = vec![json!({"type":"session","version":version})];
        for (i, body) in ["old", "kept", "summary", "after"].iter().enumerate() {
            let mut v = if i == 2 {
                json!({"type":"compaction","summary":body,"firstKeptEntryIndex":2,"firstKeptEntryId":"1"})
            } else {
                json!({"type":"message","message":{"role":"user","content":body}})
            };
            if version == 3 {
                v["id"] = json!(i.to_string());
                v["parentId"] = json!(i.checked_sub(1).map(|i| i.to_string()));
            }
            lines.push(v);
        }
        fs::write(
            &path,
            lines.iter().map(|v| format!("{v}\n")).collect::<String>(),
        )?;
        let rows = read(&path, "pi", None)?.rows;
        assert_eq!(
            rows.iter().map(|r| text(&r["text"])).collect::<Vec<_>>(),
            ["summary", "kept", "after"]
        );
    }
    Ok(())
}
#[test]
fn branch_change_reprojects_only_active_messages() -> Result<()> {
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pi.jsonl");
    let mut out = fs::File::create(&path)?;
    writeln!(out, "{}", json!({"type":"session","version":3}))?;
    let message = |id, parent: Option<&str>, role| json!({"type":"message","id":id,"parentId":parent,"message":{"role":role,"content":id}});
    writeln!(out, "{}", message("q", None, "user"))?;
    writeln!(out, "{}", message("old", Some("q"), "assistant"))?;
    let first = read(&path, "pi", None)?;
    write!(out, "{}", message("new", Some("q"), "assistant"))?;
    let pending = read(&path, "pi", Some(first.mark))?;
    assert!(pending.rows.is_empty());
    writeln!(out)?;
    let next = read(&path, "pi", Some(pending.mark))?;
    assert!(next.replace);
    assert_eq!(next.rows, read(&path, "pi", None)?.rows);
    assert_eq!(next.rows.len(), 2);
    assert_eq!(next.rows[1]["text"], "new");
    drop(out);
    fs::write(
        path.with_extension("jsonl.zst"),
        zstd::encode_all(fs::File::open(&path)?, 1)?,
    )?;
    fs::remove_file(&path)?;
    let archived = read(&path, "pi", None)?;
    assert_eq!(archived.rows, next.rows);
    let reopened = read(&path, "pi", Some(archived.mark))?;
    assert!(!reopened.replace && reopened.rows.is_empty());
    Ok(())
}
