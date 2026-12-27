//! Adapted from Orca bab3c9a4 journal-pi-active-branch.ts, MIT, Lovecast Inc.
//! Index offsets rather than keeping tool outputs and images in memory.
use super::*;

impl Reader {
    pub(super) fn pi_file(&mut self, path: &Path) -> Result<()> {
        let mut file = BufReader::new(fs::File::open(path)?);
        let mut line = Vec::new();
        loop {
            let mut offset = self.mark.offset;
            file.seek(SeekFrom::Start(offset))?;
            let mut index = HashMap::new();
            let mut compactions = HashMap::new();
            let mut leaf = self.mark.pi_leaf.clone();
            let mut switched = false;
            loop {
                line.clear();
                let n = file.read_until(b'\n', &mut line)?;
                if line.last() != Some(&b'\n') {
                    break;
                }
                let at = offset;
                offset += n as u64;
                let Ok(v) = serde_json::from_slice::<V>(&line) else {
                    continue;
                };
                let file_index = self.mark.pi_index;
                self.mark.pi_index += 1;
                if v["type"] == "session" {
                    self.mark.pi_tree = v["version"].as_u64().unwrap_or(1) >= 2;
                    continue;
                }
                let legacy = !self.mark.pi_tree && v.get("parentId").is_none();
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
                if self.mark.offset != 0 && (parent != leaf || !compactions.is_empty()) {
                    switched = true;
                    break;
                }
                anyhow::ensure!(
                    index.insert(id.to_owned(), (parent, at)).is_none(),
                    "Pi 分支 ID 重复"
                );
                leaf = Some(id.to_owned());
            }
            if switched {
                self.mark = Mark {
                    sent: std::mem::take(&mut self.mark.sent),
                    ..Default::default()
                };
                self.rows.clear();
                self.replace = true;
                continue;
            }
            let mut current = leaf.clone();
            let mut branch = Vec::new();
            while current != self.mark.pi_leaf {
                let Some(id) = current else { break };
                let Some((parent, at)) = index.remove(&id) else {
                    anyhow::bail!("Pi 分支存在循环或缺失父节点");
                };
                branch.push((id, at));
                current = parent;
            }
            branch.reverse();
            if let Some(pos) = branch
                .iter()
                .rposition(|(id, _)| compactions.contains_key(id))
            {
                let kept = compactions[&branch[pos].0]
                    .as_ref()
                    .and_then(|key| branch[..pos].iter().position(|(id, _)| id == key))
                    .unwrap_or(pos);
                branch[kept..=pos].rotate_right(1);
                branch.drain(..kept);
            }
            for (id, at) in branch {
                file.seek(SeekFrom::Start(at))?;
                line.clear();
                file.read_until(b'\n', &mut line)?;
                let v = serde_json::from_slice::<V>(&line)?;
                anyhow::ensure!(
                    id.starts_with('#') || v["id"] == id,
                    "读取期间 Pi 文件已更改"
                );
                self.pi(format!("native:pi:{id}"), &v);
            }
            self.mark.pi_leaf = leaf;
            self.mark.offset = offset;
            return Ok(());
        }
    }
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
    Ok(())
}
