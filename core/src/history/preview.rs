use super::*;

#[test]
fn preview_matches_complete_tail() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.jsonl");
    let mut lines = String::from("{\"type\":\"session_meta\",\"payload\":{}}\n");
    for i in 0..1200 {
        lines.push_str(&json!({"type":"event_msg","payload":{"type":"user_message","message":format!("{i} {}","a".repeat(960))}}).to_string());
        lines.push('\n');
    }
    lines.push_str("{\"partial\":");
    fs::write(&path, lines)?;
    let tail = tail_preview(&path)?;
    assert!(tail.len() >= 30);
    let all = read(&path, "codex", None)?.rows;
    assert_eq!(all[all.len() - tail.len()..], tail);
    Ok(())
}

#[test]
fn paginated_preview_uses_completed_items_and_segment_identity() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.jsonl");
    let meta = json!({"type":"session_meta","payload":{"history_mode":"paginated","id":"segment"}});
    let mut lines = format!(
        "{meta}\n{}\n",
        json!({"type":"ignored","data":"x".repeat(1100000)})
    );
    for (i, payload) in [
        json!({"type":"task_started","turn_id":"turn"}),
        json!({"type":"item_completed","turn_id":"turn","item":{"type":"UserMessage","id":"u","text":"question"}}),
        json!({"type":"item_completed","turn_id":"turn","item":{"type":"AgentMessage","id":"a","text":"answer"}}),
        json!({"type":"task_complete","turn_id":"turn"}),
    ].into_iter().enumerate() {
        lines.push_str(&format!("{}\n", json!({"ordinal":i+2,"type":"event_msg","payload":payload})));
    }
    fs::write(&path, &lines)?;
    let full = read(&path, "codex", None)?.rows;
    assert!(!full.is_empty());
    assert_eq!(tail_preview(&path)?, full);
    let mut linked = meta.clone();
    linked["payload"]["history_base"] = json!({"thread_id":uuid::Uuid::new_v4().to_string(),"end_byte_offset":100,"end_ordinal_exclusive":1});
    let mut short = format!("{linked}\n");
    for line in lines.lines().skip(2) {
        short.push_str(line);
        short.push('\n');
    }
    fs::write(&path, short)?;
    assert_eq!(tail_preview(&path)?, full);
    let packed = path.with_extension("jsonl.zst");
    fs::write(&path, &lines)?;
    fs::write(&packed, zstd::encode_all(fs::File::open(&path)?, 1)?)?;
    fs::remove_file(&path)?;
    assert_eq!(tail_preview(&path)?, full);
    assert_eq!(tail_preview(&packed)?, full);
    assert_eq!(read(&packed, "codex", None)?.rows, full);
    let continuation = format!(
        "{linked}\n{}\n{}\n{}\n",
        json!({"ordinal":2,"type":"event_msg","payload":{"type":"task_started","turn_id":"turn"}}),
        json!({"ordinal":3,"type":"event_msg","payload":{"type":"item_completed","turn_id":"turn","item":{"type":"AgentMessage","phase":"final_answer","id":"a","text":"answer"}}}),
        json!({"ordinal":4,"type":"event_msg","payload":{"type":"task_complete","turn_id":"turn"}})
    );
    fs::write(&path, &continuation)?;
    assert_eq!(
        tail_preview(&path)?.last().map(|r| text(&r["text"])),
        Some("answer")
    );
    fs::write(&path, continuation.replace("final_answer", "commentary"))?;
    assert!(tail_preview(&path)?.is_empty());
    let resumed = continuation.replace("task_started", "ignored");
    fs::write(&path, &resumed)?;
    assert_eq!(tail_preview(&path)?.len(), 1);
    fs::write(&path, resumed.replace("task_complete", "ignored"))?;
    assert!(tail_preview(&path)?.is_empty());
    fs::write(
        &path,
        resumed
            .replace("task_complete", "turn_aborted")
            .replace("final_answer", "commentary"),
    )?;
    assert_eq!(tail_preview(&path)?[0]["turn"]["status"], "interrupted");
    fs::write(&path, lines.replace("task_started", "ignored"))?;
    assert!(tail_preview(&path)?.is_empty());
    Ok(())
}

// Disposable first paint only. Never commit the partial parser's checkpoint.
pub(crate) fn tail_preview(path: &Path) -> Result<Vec<V>> {
    let record = if path.extension().is_some_and(|s| s == "zst") {
        path.file_stem().map(Path::new).unwrap_or(path)
    } else {
        path
    };
    if record.extension().is_none_or(|s| s != "jsonl") {
        return Ok(vec![]);
    }
    if let Some(archive) = packed(path) {
        // Zstd is forward-only. Keep just the final MiB and its physical offset.
        let mut input = BufReader::new(unpack(&archive)?);
        let mut header = Vec::new();
        input.by_ref().take(65536).read_until(b'\n', &mut header)?;
        let meta: V = serde_json::from_slice(&header)?;
        if meta["payload"]["history_mode"] != "paginated" {
            return Ok(vec![]);
        }
        let mut tail = vec![0; 1 << 20];
        let mut end = 0usize;
        loop {
            let at = end % tail.len();
            let n = input.read(&mut tail[at..])?;
            if n == 0 {
                break;
            }
            end += n;
        }
        let kept = end.min(tail.len());
        tail.truncate(kept);
        if kept < end {
            tail.rotate_left(end % kept);
        }
        return preview_window(
            std::io::Cursor::new(tail),
            meta,
            kept as u64,
            (header.len() + end - kept) as u64,
            kept == end,
        );
    }
    let mut file = BufReader::new(fs::File::open(path)?);
    let end = file.get_ref().metadata()?.len();
    let mut header = Vec::new();
    file.by_ref().take(65536).read_until(b'\n', &mut header)?;
    let meta: V = serde_json::from_slice(&header)?;
    preview_window(file, meta, end, 0, false)
}

fn preview_window(
    mut file: impl BufRead + Seek,
    meta: V,
    end: u64,
    base: u64,
    starts_on_record: bool,
) -> Result<Vec<V>> {
    let paginated = meta["payload"]["history_mode"] == "paginated";
    if (end < 1048576 && meta["payload"]["history_base"].is_null())
        || meta["type"] != "session_meta"
        || (!paginated && !meta["payload"]["history_base"].is_null())
        || (paginated && text(&meta["payload"]["id"]).is_empty())
    {
        return Ok(vec![]);
    }
    for len in [65536, 262144, 1048576] {
        let len = end.min(len);
        let start = end - len;
        file.seek(SeekFrom::Start(start))?;
        let skip = if start == 0 && starts_on_record {
            0
        } else {
            file.by_ref().take(len).skip_until(b'\n')? as u64
        };
        let mut reader = Reader::default();
        reader.mark.offset = base + start + skip;
        reader.codex("native:0".into(), &meta);
        let mut input = file.by_ref().take(len - skip);
        if paginated {
            // Only start at an explicit native turn; earlier items may belong to a parent.
            let mut line = Vec::new();
            let mut continuation = None;
            loop {
                line.clear();
                let n = input.read_until(b'\n', &mut line)?;
                if n == 0 || !line.ends_with(b"\n") {
                    break;
                }
                let offset = reader.mark.offset;
                reader.mark.offset += n as u64;
                let Some(record) = record_line(&line, offset)? else {
                    continue;
                };
                let event = &record["payload"];
                if record["type"] != "event_msg" || !record["ordinal"].is_u64() {
                    continue;
                }
                let turn = text(&event["turn_id"]);
                if turn.is_empty() {
                    continue;
                }
                if event["type"] == "task_started" {
                    continuation = None;
                    reader.codex(format!("native:{offset}"), &record);
                    break;
                }
                // An unusually long turn can start before this window. Only its
                // last identified reply and the matching terminal event are usable.
                if event["type"] == "item_completed"
                    && event["item"]["type"] == "AgentMessage"
                    && !text(&event["item"]["id"]).is_empty()
                {
                    continuation = Some((offset, record, None));
                } else if let Some((_, item, terminal)) = &mut continuation {
                    if item["payload"]["turn_id"] != turn || terminal.is_some() {
                        continuation = None;
                    } else if matches!(text(&event["type"]), "task_complete" | "turn_aborted")
                        && event["error"].is_null()
                    {
                        *terminal = Some((offset, record));
                    }
                }
            }
            if let Some((at, item, Some((stop, event)))) = continuation
                && (item["payload"]["item"]["phase"] == "final_answer"
                    || event["payload"]["type"] == "turn_aborted")
            {
                reader.codex(format!("native:{at}"), &item);
                reader.codex(format!("native:{stop}"), &event);
                return Ok(reader.rows);
            }
        }
        reader.codex_lines(input)?;
        let n = reader.rows.len();
        if !paginated && n < 30 && len < 1048576 {
            continue;
        }
        if let Some(first) = reader
            .rows
            .iter()
            .enumerate()
            .skip(n.saturating_sub(100))
            .find(|(_, e)| e["kind"] == "user")
            .map(|(i, _)| i)
        {
            return Ok(reader.rows.split_off(first));
        }
        if paginated
            && !meta["payload"]["history_base"].is_null()
            && let Some(row) = reader.rows.last()
            && row["kind"] == "assistant"
            && row["turn"]["phase"] == "final_answer"
            && row["turn"]["status"] == "completed"
            && !text(&row["turn"]["id"]).is_empty()
            && !text(&row["turn"]["itemId"]).is_empty()
        {
            return Ok(reader.rows.split_off(n - 1));
        }
        if start == 0 {
            break;
        }
    }
    Ok(vec![])
}
