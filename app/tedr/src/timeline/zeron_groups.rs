// Adapted from zeronsh/zeron b0e62255, transcript.rs rows_for_entry (compact)
// and proto/src/view.rs tool_group_summary. Copyright 2026 Wing, MIT.
use super::model::Message;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use tedr_protocol::timeline::ToolClass;

pub(super) struct Group {
    pub visible: Vec<usize>,
    pub linked: HashMap<usize, Vec<usize>>,
    pub summary: String,
    pub failed: bool,
    pub done: bool,
}

// tedr receives separate result and patch entries; Zeron receives tool parts.
pub(super) fn rows_for_entry(
    messages: &[Message],
    turn: Range<usize>,
    done: bool,
) -> Option<Group> {
    let entry = |i: usize| &messages[i].entry;
    if turn.is_empty() {
        return None;
    }
    let parts = turn.collect::<Vec<_>>();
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
        if e.kind != "tool"
            && e.tool_activity()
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
            _ => match e.tool_class() {
                ToolClass::Command => commands += 1,
                ToolClass::Edit => {
                    edited.insert(
                        chat_list::rows::file_name(&e.text).unwrap_or_else(|| e.text.clone()),
                    );
                }
                ToolClass::Read => reads += 1,
                ToolClass::Search => searches += 1,
                ToolClass::Fetch => fetches += 1,
                ToolClass::Tasks => todos += 1,
                ToolClass::SubAgent | ToolClass::Other(_) => other += 1,
            },
        }
    }
    let mut segments = Vec::new();
    let helpers = visible
        .iter()
        .all(|&i| entry(i).tool_class() == ToolClass::SubAgent);
    if helpers {
        let label = if running.is_some() {
            "正在执行"
        } else if failed > 0 {
            "已结束"
        } else {
            "已完成"
        };
        segments.push(format!("{label} {} 个子任务", visible.len()));
        other = 0;
    }
    if thoughts > 0 {
        segments.push("思考过程".to_owned());
    }
    if notes > 0 {
        segments.push(format!("{notes} 条说明"));
    }
    if commands > 0 {
        segments.push(format!("已运行 {commands} 条命令"));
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
    if running.is_some() && !helpers {
        segments.insert(
            0,
            if commands > 0 {
                "正在执行命令"
            } else {
                "正在处理"
            }
            .into(),
        );
    }
    Some(Group {
        visible,
        linked,
        summary: segments.join(" · "),
        failed: failed > 0,
        done: done && running.is_none(),
    })
}
