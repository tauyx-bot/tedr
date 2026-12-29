//! Orca bab3c9a4, claude-edit-patch.ts (Lovecast Inc., MIT), adapted for unified diffs.
use super::*;
use std::fmt::Write;
use tedr_protocol::timeline::Entry;

pub(super) fn entry(frame: &V, call: &str) -> Option<Entry> {
    let result = frame["tool_use_result"]
        .as_object()
        .or_else(|| frame["toolUseResult"].as_object())?;
    let path = result.get("filePath")?.as_str()?;
    if path.is_empty() || path.contains(['\r', '\n']) {
        return None;
    }
    let mut patch = format!("--- {path}\n+++ {path}\n");
    let hunks = result.get("structuredPatch")?.as_array()?;
    if hunks.is_empty() {
        return None;
    }
    for h in hunks {
        let lines = h["lines"].as_array()?;
        let (mut old, mut new) = (0u64, 0u64);
        for line in lines {
            let line = line.as_str()?;
            if line.contains('\n') {
                return None;
            }
            match line.as_bytes().first()? {
                b'-' => old += 1,
                b'+' => new += 1,
                b' ' => {
                    old += 1;
                    new += 1;
                }
                b'\\' => (),
                _ => return None,
            }
        }
        if h["oldLines"].as_u64().is_some_and(|n| n != old)
            || h["newLines"].as_u64().is_some_and(|n| n != new)
        {
            return None;
        }
        writeln!(
            patch,
            "@@ -{},{old} +{},{new} @@",
            h["oldStart"].as_u64()?,
            h["newStart"].as_u64()?
        )
        .ok()?;
        for line in lines {
            writeln!(patch, "{}", line.as_str()?).ok()?;
        }
    }
    Some(Entry {
        id: format!("diff:{}", json!([call, path])),
        kind: "diff".into(),
        name: Some(path.into()),
        call_id: Some(call.into()),
        text: crate::history::cut(patch),
        ..Default::default()
    })
}

#[test]
fn resolved_patch_requires_a_single_successful_result() {
    let mut block = json!({"type":"tool_result","tool_use_id":"edit","content":"done"});
    let mut frame = json!({"message":{"content":[block]},"toolUseResult":{"filePath":"demo.rs","structuredPatch":[{"oldStart":7,"newStart":7,"lines":[" a","-b","+c"]}]}});
    let rows = claude::tool(&block, &frame);
    assert_eq!(
        rows[2].text,
        "--- demo.rs\n+++ demo.rs\n@@ -7,2 +7,2 @@\n a\n-b\n+c\n"
    );
    block["is_error"] = json!(true);
    assert_eq!(claude::tool(&block, &frame).len(), 2);
    block["is_error"] = json!(false);
    frame["message"]["content"] = json!([block, block]);
    assert_eq!(claude::tool(&block, &frame).len(), 2);
}
