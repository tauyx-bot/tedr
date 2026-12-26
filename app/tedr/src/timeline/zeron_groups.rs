// Adapted from zeronsh/zeron b0e62255, transcript.rs rows_for_entry (compact)
// and proto/src/view.rs tool_group_summary. Copyright 2026 Wing, MIT.
use super::model::Message;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

pub(super) struct Group {
    pub visible: Vec<usize>,
    pub linked: HashMap<usize, Vec<usize>>,
    pub summary: String,
    pub failed: bool,
    pub done: bool,
}

// tedr receives separate result and patch entries; Zeron receives tool parts.
pub(super) fn rows_for_entry(messages: &[Message], turn: Range<usize>) -> Option<Group> {
    let entry = |i: usize| &messages[i].entry;
    let work = |i| {
        matches!(
            entry(i).kind.as_str(),
            "tool" | "result" | "diff" | "thinking"
        )
    };
    let last = turn.clone().rfind(|&i| work(i))?;
    let mut reply_start = turn
        .clone()
        .rfind(|&i| entry(i).kind == "assistant" && !entry(i).text.trim().is_empty());
    if let Some(start) = &mut reply_start {
        while *start > turn.start
            && entry(*start - 1).kind == "assistant"
            && !entry(*start - 1).text.trim().is_empty()
        {
            *start -= 1;
        }
    }
    let done = reply_start.is_some_and(|i| i > last);
    let parts = turn
        .filter(|&i| work(i) || (done && i < last && entry(i).kind == "assistant"))
        .collect::<Vec<_>>();
    let owners = parts
        .iter()
        .filter_map(|&i| {
            let e = entry(i);
            if e.kind != "tool" {
                return None;
            }
            e.call_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|id| (id, i))
        })
        .collect::<HashMap<_, _>>();
    let mut linked: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut visible = vec![];
    for i in parts {
        let e = entry(i);
        if matches!(e.kind.as_str(), "result" | "diff")
            && let Some(owner) = e.call_id.as_deref().and_then(|k| owners.get(k))
        {
            linked.entry(*owner).or_default().push(i);
        } else {
            visible.push(i);
        }
    }
    let (
        mut commands,
        mut reads,
        mut searches,
        mut fetches,
        mut todos,
        mut other,
        mut failed,
        mut thoughts,
        mut notes,
    ) = (0, 0, 0, 0, 0, 0, 0, 0, 0);
    let mut edited = HashSet::new();
    let mut running = None;
    for &i in &visible {
        let e = entry(i);
        let children = linked.get(&i).into_iter().flatten().map(|&j| entry(j));
        let name = e.name.as_deref().unwrap_or("工具");
        if e.status.as_deref() == Some("running") {
            running = Some(name);
        }
        if std::iter::once(e)
            .chain(children.clone())
            .any(|v| matches!(v.status.as_deref(), Some("failed" | "error")))
        {
            failed += 1;
        }
        let paths = children
            .filter(|v| v.kind == "diff")
            .filter_map(|v| v.name.as_deref())
            .collect::<Vec<_>>();
        match e.kind.as_str() {
            "thinking" => thoughts += 1,
            "assistant" => notes += 1,
            "diff" => {
                edited.insert(e.name.clone().unwrap_or_else(|| e.id.clone()));
            }
            _ if !paths.is_empty() => edited.extend(paths.into_iter().map(str::to_owned)),
            _ => match name.to_ascii_lowercase().as_str() {
                "exec" | "bash" | "shell" | "exec_command" | "commandexecution" => commands += 1,
                "write" | "edit" | "write_file" | "edit_file" | "apply_patch" | "filechange" => {
                    edited.insert(
                        chat_list::rows::file_name(&e.text).unwrap_or_else(|| e.text.clone()),
                    );
                }
                "read" | "read_file" => reads += 1,
                "search" | "grep" | "glob" | "websearch" | "web_search" => searches += 1,
                "fetch" | "webfetch" | "web_fetch" => fetches += 1,
                "todo" | "todowrite" | "update_plan" => todos += 1,
                _ => other += 1,
            },
        }
    }
    let mut segments = Vec::new();
    if thoughts > 0 {
        segments.push("思考过程".to_owned());
    }
    if notes > 0 {
        segments.push(format!("{notes} 条说明"));
    }
    if commands > 0 {
        segments.push(format!("执行 {commands} 条命令"));
    }
    if !edited.is_empty() {
        segments.push(format!("修改 {} 个文件", edited.len()));
    }
    if reads > 0 {
        segments.push(format!("读取 {reads} 个文件"));
    }
    if searches > 0 {
        segments.push(format!("搜索 {searches} 次"));
    }
    if fetches > 0 {
        segments.push(format!("获取 {fetches} 个页面"));
    }
    if todos > 0 {
        segments.push("更新任务".into());
    }
    if other > 0 {
        segments.push(format!("调用 {other} 次工具"));
    }
    if failed > 0 {
        segments.push(format!("{failed} 项失败"));
    }
    if let Some(name) = running {
        segments.insert(0, format!("正在执行 {name}"));
    }
    Some(Group {
        visible,
        linked,
        summary: segments.join(" · "),
        failed: failed > 0,
        done: done && running.is_none(),
    })
}
