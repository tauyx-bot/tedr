//! Orca bab3c9a4 codex-image-item-translation.ts, Copyright 2026 Lovecast Inc., MIT.
use super::*;
use tedr_protocol::timeline::{Entry, TurnMeta};

const MAX_REFERENCE: usize = 8 * 1024;

fn preview(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > MAX_REFERENCE {
        return None;
    }
    let (mime, data) = if let Some(uri) = raw.strip_prefix("data:") {
        uri.split_once(";base64,")?
    } else {
        ("image/png", raw)
    };
    if !matches!(mime, "image/png" | "image/jpeg" | "image/webp") {
        return None;
    }
    let data: String = data.chars().filter(|c| !c.is_whitespace()).collect();
    if data.is_empty()
        || base64::engine::general_purpose::STANDARD
            .decode(&data)
            .is_err()
    {
        return None;
    }
    let uri = format!("data:{mime};base64,{data}");
    (uri.len() <= MAX_REFERENCE).then_some(uri)
}

pub(crate) fn generation(item: &V) -> Option<Entry> {
    let id = item["id"].as_str().filter(|s| !s.is_empty())?;
    let status = item["status"].as_str()?;
    let (state, label, image) = if !item["failure"].is_null() || status == "failed" {
        ("failed", "图片生成失败", None)
    } else if status == "completed" {
        let image = preview(text(&item["result"]));
        (
            "completed",
            if image.is_some() {
                "生成的图片"
            } else {
                "图片已生成，预览不可用"
            },
            image,
        )
    } else if matches!(status, "in_progress" | "inProgress" | "generating") {
        ("running", "正在生成图片…", None)
    } else {
        ("unavailable", "图片预览不可用", None)
    };
    Some(Entry {
        id: id.into(),
        kind: if image.is_some() { "image" } else { "notice" }.into(),
        text: label.into(),
        image,
        status: Some(state.into()),
        blocks: vec![tedr_protocol::timeline::ContentBlock::OutputImage],
        turn: TurnMeta {
            item_id: Some(id.into()),
            ..Default::default()
        },
        ..Default::default()
    })
}
