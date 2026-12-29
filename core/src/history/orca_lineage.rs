//! Orca bab3c9a4 codex-local-history.ts and codex-rollout-history-source.ts.
//! Copyright (c) 2026 Lovecast Inc., MIT. See core/UPSTREAM.md.
use super::*;
use anyhow::{Context, ensure};
use std::collections::HashSet;
use uuid::Uuid;

pub(super) const LINE_LIMIT: usize = 16 * 1024 * 1024;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckpointHeader<'a> {
    #[serde(rename = "timestamp")]
    _timestamp: &'a str,
    #[serde(default, rename = "ordinal")]
    _ordinal: u64,
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(rename = "payload")]
    _payload: serde::de::IgnoredAny,
}

// Orca transcript-stream-lines.ts: retain the physical byte count and only the
// outer fields of an oversized, non-visible Codex compaction checkpoint.
pub(super) fn rollout_line(
    input: &mut impl BufRead,
    line: &mut Vec<u8>,
    limit: usize,
) -> Result<usize> {
    let mut n = input
        .by_ref()
        .take(limit as u64 + 1)
        .read_until(b'\n', line)?;
    if n <= limit || line.last() == Some(&b'\n') {
        return Ok(n);
    }
    let start = memchr::memmem::find(line, b"\"payload\"")
        .and_then(|key| memchr::memchr(b'{', &line[key..]).map(|offset| key + offset))
        .context("Codex 历史消息超过大小限制")?;
    // Validate the outer object with an empty payload, without copying the prefix.
    line.truncate(start + 1);
    line.extend_from_slice(b"}}");
    ensure!(
        serde_json::from_slice::<CheckpointHeader<'_>>(line)
            .is_ok_and(|header| header.kind == "compacted"),
        "Codex 历史消息超过大小限制"
    );
    loop {
        let buf = input.fill_buf()?;
        if buf.is_empty() {
            line.truncate(start + 1);
            return Ok(n);
        }
        let newline = memchr::memchr(b'\n', buf);
        let used = newline.map_or(buf.len(), |i| i + 1);
        input.consume(used);
        n += used;
        if newline.is_some() {
            line.push(b'\n');
            return Ok(n);
        }
    }
}

#[test]
fn checkpoint_payload_boundary_obeys_json_syntax() -> Result<()> {
    for (field, valid) in [
        (" \t\"payload\" : \t{", true),
        ("\"payload\":[{", false),
        ("\"other\":{\"payload\":{", false),
        ("\"payload\":null,\"other\":{", false),
    ] {
        let data = format!(
            "{{\"timestamp\":\"t\",\"type\":\"compacted\",{field}\"text\":\"{}\"}}}}\n",
            "a".repeat(256)
        );
        let mut line = Vec::new();
        let result = rollout_line(&mut data.as_bytes(), &mut line, 128);
        if valid {
            assert_eq!(result?, data.len());
            assert_eq!(serde_json::from_slice::<V>(&line)?["payload"], json!({}));
        } else {
            assert!(result.is_err(), "{field}");
        }
    }
    Ok(())
}

#[test]
fn checkpoint_header_uses_json_fields_without_discarding_visible_records() -> Result<()> {
    let parse = |header: &str| -> Result<Vec<u8>> {
        let data = format!(
            "{{{header},\"payload\":{{\"padding\":\"{}\"}}}}\n",
            "x".repeat(256)
        );
        let mut line = Vec::new();
        rollout_line(&mut data.as_bytes(), &mut line, 128)?;
        Ok(line)
    };
    let line = parse(r#""type": "compacted", "timestamp": "t", "ordinal": 7"#)?;
    assert_eq!(
        serde_json::from_slice::<V>(&line)?,
        json!({"type":"compacted","timestamp":"t","ordinal":7,"payload":{}})
    );
    for header in [
        r#""timestamp":"t","type":"response_item""#,
        r#""timestamp":"t","type":"compacted","text":"visible""#,
        r#""timestamp":"t","type":"response_item","type":"compacted""#,
        r#""timestamp":"t","ordinal":-1,"type":"compacted""#,
    ] {
        assert!(parse(header).is_err());
    }
    Ok(())
}

#[test]
fn oversized_checkpoint_waits_for_newline_across_buffers() -> Result<()> {
    let start = r#"{"timestamp":"t","type":"compacted","payload":{"#;
    let record = format!("{start}\"text\":\"{}\"}}}}\r", "中文".repeat(80));
    for capacity in [1, 7, 64, 1024] {
        for suffix in ["", "\n"] {
            let data = format!("{record}{suffix}");
            let mut input = BufReader::with_capacity(capacity, data.as_bytes());
            let mut line = Vec::new();
            assert_eq!(rollout_line(&mut input, &mut line, 80)?, data.len());
            assert_eq!(line.ends_with(b"\n"), !suffix.is_empty());
        }
    }
    Ok(())
}

#[test]
fn oversized_checkpoint_keeps_ordinal_and_physical_boundary() -> Result<()> {
    let full = format!("{}\n", json!({"padding":"x".repeat(512)}));
    let start = r#"{"timestamp":"t","ordinal":17,"type":"compacted","payload":{"#;
    let record = format!("{start}{}}}\n", &full[1..full.len() - 1]);
    let mut line = Vec::new();
    let data = format!("{record}next\n");
    let mut input = BufReader::with_capacity(9, data.as_bytes());
    assert_eq!(rollout_line(&mut input, &mut line, 96)?, record.len());
    let result: V = serde_json::from_slice(&line)?;
    assert_eq!(result["ordinal"], 17);
    assert_eq!(result["payload"], json!({}));
    line.clear();
    input.read_until(b'\n', &mut line)?;
    assert_eq!(line, b"next\n");
    line.clear();
    rollout_line(&mut record.trim_end().as_bytes(), &mut line, 96)?;
    assert_ne!(line.last(), Some(&b'\n'));
    assert!(serde_json::from_slice::<V>(&line).unwrap_err().is_eof());
    line.clear();
    assert!(rollout_line(&mut full.as_bytes(), &mut line, 96).is_err());
    Ok(())
}

#[test]
fn parent_thread_id_accepts_only_uuid_strings() {
    let id = Uuid::new_v4();
    let position = |thread_id: V| {
        Position::deserialize(
            &json!({"thread_id":thread_id, "end_ordinal_exclusive":3, "end_byte_offset":42}),
        )
    };
    for value in [
        id.to_string(),
        id.simple().to_string(),
        id.urn().to_string(),
    ] {
        assert_eq!(position(json!(value)).unwrap().thread_id, id);
    }
    for value in [V::Null, json!(id.as_bytes()), json!("invalid"), json!(42)] {
        assert!(position(value).is_err());
    }
}

#[derive(Deserialize)]
struct Position {
    thread_id: Uuid,
    end_ordinal_exclusive: u64,
    end_byte_offset: u64,
}

fn physical_id(path: &Path) -> Option<Uuid> {
    let name = path.file_name()?.to_str()?;
    let stem = name
        .strip_suffix(".zst")
        .unwrap_or(name)
        .strip_suffix(".jsonl")?
        .strip_prefix("rollout-")?;
    let (time, ids) = stem.split_at_checked(19)?;
    chrono::NaiveDateTime::parse_from_str(time, "%Y-%m-%dT%H-%M-%S").ok()?;
    let ids = ids.strip_prefix('-')?;
    let physical = if let Some((logical, physical)) = ids.split_once('_') {
        Uuid::parse_str(logical).ok()?;
        physical
    } else {
        ids
    };
    Uuid::parse_str(physical).ok()
}

fn sources(selected: &Path) -> Result<HashMap<Uuid, PathBuf>> {
    let home = selected
        .ancestors()
        .find(|dir| {
            matches!(
                dir.file_name().and_then(|s| s.to_str()),
                Some("sessions" | "archived_sessions")
            )
        })
        .and_then(Path::parent)
        .context("Codex 历史不在会话目录内")?
        .canonicalize()?;
    let mut paths = HashMap::new();
    for name in ["sessions", "archived_sessions"] {
        let store = home.join(name);
        if !store.is_dir() {
            continue;
        }
        ensure!(
            store.canonicalize()?.starts_with(&home),
            "Codex 历史目录越界"
        );
        let mut files_in_store = Vec::new();
        files(&store, 4, &mut files_in_store);
        files_in_store.sort_unstable();
        for file in files_in_store {
            if let Some(id) = physical_id(&file) {
                paths.entry(id).or_insert(file);
            }
        }
    }
    Ok(paths)
}

fn open(path: &Path) -> Result<Box<dyn BufRead + '_>> {
    if path.extension().is_some_and(|x| x == "zst") {
        return Ok(Box::new(BufReader::new(unpack(path)?)));
    }
    Ok(Box::new(BufReader::new(fs::File::open(path)?)))
}

fn header(path: &Path) -> Result<(Vec<u8>, Option<Position>, bool)> {
    let mut file = open(path)?;
    let mut line = Vec::new();
    loop {
        line.clear();
        if file
            .by_ref()
            .take(16 * 1024 * 1024 + 1)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        ensure!(line.len() <= 16 * 1024 * 1024, "Codex 历史头过大");
        if !line.iter().all(u8::is_ascii_whitespace) {
            break;
        }
    }
    let record = serde_json::from_slice::<V>(&line).unwrap_or_default();
    if record["type"] != "session_meta" {
        return Ok((line, None, false));
    }
    let meta = &record["payload"];
    let pos = Option::<Position>::deserialize(&meta["history_base"])?;
    if let Some(ref pos) = pos {
        ensure!(
            pos.end_byte_offset > 0 && pos.end_ordinal_exclusive > 0,
            "Codex 父记录边界无效"
        );
    }
    Ok((line, pos, meta["history_mode"] == "paginated"))
}

impl Reader {
    pub(super) fn ancestors(&mut self, selected: &Path) -> Result<()> {
        let (head, base, paginated) = header(selected)?;
        let Some(mut end) = base else { return Ok(()) };
        ensure!(paginated, "Codex 子记录不是分页格式");
        let stores = sources(selected)?;
        let mut seen = HashSet::new();
        if let Some(id) = physical_id(selected) {
            seen.insert(id);
        }
        let mut segments = Vec::new();
        loop {
            ensure!(seen.insert(end.thread_id), "Codex 历史存在循环引用");
            let path = stores
                .get(&end.thread_id)
                .context("Codex 父会话历史不可用")?;
            let (expected, parent, valid) = header(path)?;
            ensure!(valid, "Codex 父记录不是分页格式");
            let start = parent.as_ref().map_or(0, |p| p.end_ordinal_exclusive);
            ensure!(
                start < end.end_ordinal_exclusive,
                "Codex 父记录序号范围无效"
            );
            segments.push((path, start, end, expected));
            let Some(next) = parent else {
                break;
            };
            end = next;
        }
        for (path, mut ordinal, end, expected) in segments.into_iter().rev() {
            let mut input = open(path)?.take(end.end_byte_offset);
            let mut line = Vec::new();
            let mut first = true;
            let mut reader = Reader::default();
            loop {
                line.clear();
                if rollout_line(&mut input, &mut line, LINE_LIMIT)? == 0 {
                    break;
                }
                // Some paginated writers include the opening brace of the next record.
                // Every preceding line, including the last ordinal, has already passed validation.
                if ordinal == end.end_ordinal_exclusive && input.limit() == 0 && line == b"{" {
                    break;
                }
                ensure!(line.last() == Some(&b'\n'), "Codex 父记录行边界无效");
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                if first {
                    ensure!(line == expected, "读取期间 Codex 父记录已变化");
                    first = false;
                }
                let record = serde_json::from_slice::<V>(&line)?;
                ensure!(
                    record["ordinal"] == ordinal && ordinal < end.end_ordinal_exclusive,
                    "Codex 父记录序号不连续"
                );
                reader.codex(format!("native:{ordinal}"), &record);
                ordinal += 1;
            }
            ensure!(
                input.limit() == 0 && ordinal == end.end_ordinal_exclusive,
                "Codex 父记录前缀不完整"
            );
            for mut row in reader.rows {
                row["id"] = json!(format!("native:{}:{}", end.thread_id, text(&row["id"])));
                if let Some(turn) = row["turn"]["id"].as_str() {
                    row["turn"]["id"] = json!(format!("{}:{turn}", end.thread_id));
                }
                self.rows.push(row);
            }
        }
        ensure!(header(selected)?.0 == head, "读取期间 Codex 子记录已变化");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use uuid::Uuid;

    fn segment(root: &Path, id: Uuid, physical: &str, word: &str, base: V) -> Result<(PathBuf, V)> {
        let start = base["end_ordinal_exclusive"].as_u64().unwrap_or(0);
        let path = root.join(format!("rollout-2026-10-27T00-00-00-{physical}.jsonl"));
        let mut data = String::new();
        for (i,mut record) in [
            json!({"type":"session_meta","payload":{"id":"logical","history_mode":"paginated","history_base":base}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":word}]}}),
            json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"turn-0","item":{"type":"UserMessage","id":"u","content":[{"text":word}]}}}),
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"text":format!("{word} answer")}]}}),
            json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"turn-0","item":{"type":"AgentMessage","id":"a","content":[{"text":format!("{word} answer")}]}}}),
        ].into_iter().enumerate(){record["ordinal"]=json!(start+i as u64);data.push_str(&format!("{record}\n"));}
        fs::write(&path, &data)?;
        Ok((
            path,
            json!({"thread_id":id.to_string(),"end_ordinal_exclusive":start+5,"end_byte_offset":data.len()}),
        ))
    }

    #[test]
    fn rejects_cycles_missing_parents_and_invalid_boundaries() -> Result<()> {
        let root = tempfile::tempdir()?;
        let sessions = root.path().join("sessions");
        fs::create_dir_all(&sessions)?;
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let (parent, base) = segment(&sessions, a, &a.to_string(), "root", V::Null)?;
        for (key, value) in [
            ("thread_id", json!(b.to_string())),
            ("thread_id", json!(Uuid::new_v4().to_string())),
            ("end_byte_offset", json!(1)),
            ("end_ordinal_exclusive", json!(9)),
        ] {
            let mut position = base.clone();
            position[key] = value;
            let (child, _) = segment(&sessions, b, &b.to_string(), "child", position)?;
            assert!(read(&child, "codex", None).is_err(), "{key}");
        }
        let (child, _) = segment(&sessions, b, &b.to_string(), "child", base)?;
        fs::write(parent,b"{\"ordinal\":0,\"type\":\"session_meta\",\"payload\":{\"history_mode\":\"paginated\"}}\n")?;
        assert!(read(&child, "codex", None).is_err());
        Ok(())
    }
    #[test]
    fn ancestor_prefixes_oldest_first_exclude_later_turns() -> Result<()> {
        for (location, extra) in ["active", "archive", "compressed"]
            .into_iter()
            .flat_map(|location| [(location, 0), (location, 1), (location, 2)])
        {
            let root = tempfile::tempdir()?;
            let sessions = root.path().join("sessions");
            let archive = root.path().join("archived_sessions");
            fs::create_dir_all(&sessions)?;
            fs::create_dir_all(&archive)?;
            let [a, b, c] = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
            let (parent, base) = segment(
                if location == "active" {
                    &sessions
                } else {
                    &archive
                },
                a,
                &format!("{b}_{a}"),
                "sky",
                V::Null,
            )?;
            let mut base = base;
            base["end_byte_offset"] = json!(base["end_byte_offset"].as_u64().unwrap() + extra);
            let (_, base) = segment(&sessions, b, &b.to_string(), "leaves", base)?;
            let (child, _) = segment(&sessions, c, &c.to_string(), "ice", base)?;
            writeln!(
                fs::OpenOptions::new().append(true).open(&parent)?,
                "{}",
                json!({"ordinal":5,"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"later","text":"outside"}}})
            )?;
            if location == "compressed" {
                fs::write(
                    parent.with_extension("jsonl.zst"),
                    zstd::encode_all(fs::File::open(&parent)?, 0)?,
                )?;
                fs::remove_file(&parent)?;
            }
            if extra == 2 {
                assert!(read(&child, "codex", None).is_err());
                continue;
            }
            let result = read(&child, "codex", None)?;
            assert_eq!(
                result
                    .rows
                    .iter()
                    .map(|r| text(&r["text"]))
                    .collect::<Vec<_>>(),
                [
                    "sky",
                    "sky answer",
                    "leaves",
                    "leaves answer",
                    "ice",
                    "ice answer"
                ]
            );
            assert_eq!(
                result
                    .rows
                    .iter()
                    .map(|r| text(&r["id"]))
                    .collect::<std::collections::HashSet<_>>()
                    .len(),
                6
            );
            assert_ne!(result.rows[0]["turn"]["id"], result.rows[2]["turn"]["id"]);
            assert!(read(&child, "codex", Some(result.mark))?.rows.is_empty());
        }
        Ok(())
    }
}
