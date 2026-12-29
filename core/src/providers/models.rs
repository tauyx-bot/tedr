//! Adapted from Orca bab3c9a4: rpc-model-options, cursor-model-catalog and listCodexModelPages.
use super::*;
use agent_client_protocol::v1::schema::SessionConfigOptionCategory;
use std::collections::HashSet;

pub(super) fn levels(option: &V) -> Vec<String> {
    items(&option["options"])
        .iter()
        .flat_map(|v| {
            v["options"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(v))
        })
        .filter_map(|x| x["value"].as_str().map(str::to_owned))
        .collect()
}
pub fn pi_levels(m: &V) -> Vec<&'static str> {
    if m["reasoning"] != true {
        return vec![];
    }
    ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
        .into_iter()
        .filter(|k| match m["thinkingLevelMap"].get(k) {
            Some(v) => !v.is_null(),
            None => !matches!(*k, "max" | "xhigh"),
        })
        .collect()
}
fn pi_models(data: V) -> Result<Vec<tedr_protocol::Model>> {
    let catalog: pi_rpc::protocol::Models =
        serde_json::from_value(data).map_err(|_| anyhow::anyhow!("Pi 模型目录格式无效"))?;
    Ok(catalog
        .models
        .iter()
        .filter_map(|m| {
            let (p, id) = (text(&m["provider"]), text(&m["id"]));
            if p.is_empty() || id.is_empty() {
                return None;
            }
            Some(tedr_protocol::Model {
                id: format!("{p}/{id}"),
                name: format!("{} · {p}", m["name"].as_str().unwrap_or(id)),
                reasoning: pi_levels(m).into_iter().map(str::to_owned).collect(),
            })
        })
        .collect())
}

#[test]
fn pi_catalog_preserves_provider_and_native_levels() -> Result<()> {
    let rows = pi_models(json!({"models":[
        {"provider":"a","id":"same","reasoning":true,"thinkingLevelMap":{"high":null,"max":"max"}},
        {"provider":"b","id":"same"}, {"id":"missing-provider"}
    ]}))?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, "a/same");
    assert_eq!(
        rows[0].reasoning,
        ["off", "minimal", "low", "medium", "max"]
    );
    assert_eq!(rows[1].id, "b/same");
    assert!(rows[1].reasoning.is_empty());
    assert!(pi_models(json!({"models":null})).is_err());
    assert!(pi_models(json!({"models":[]}))?.is_empty());
    Ok(())
}

impl Agent {
    pub async fn models(kind: &str, pipe: &Pipe) -> Result<Vec<tedr_protocol::Model>> {
        let mut rows = vec![];
        match kind {
            "claude" => return Ok(pipe.claude_models.get().cloned().unwrap_or_default()),
            "codex" => {
                let mut cursor = V::Null;
                let mut seen = HashSet::new();
                for _ in 0..20 {
                    let page = pipe
                        .call(
                            "model/list",
                            json!({"limit":100,"includeHidden":false,"cursor":cursor}),
                        )
                        .await?;
                    for m in items(&page["data"]) {
                        let id = m["model"].as_str().unwrap_or(text(&m["id"]));
                        if id.is_empty() || m["hidden"] == true || !seen.insert(id.to_string()) {
                            continue;
                        }
                        rows.push(tedr_protocol::Model {
                            id: id.into(),
                            name: m["displayName"].as_str().unwrap_or(id).into(),
                            reasoning: items(&m["supportedReasoningEfforts"])
                                .iter()
                                .filter_map(|e| {
                                    e["reasoningEffort"]
                                        .as_str()
                                        .or(e.as_str())
                                        .map(str::to_owned)
                                })
                                .collect(),
                        });
                    }
                    cursor = page["nextCursor"].clone();
                    if cursor.is_null() {
                        break;
                    }
                }
                ensure!(cursor.is_null(), "目录不完整");
            }
            "pi" => {
                let data = pipe.call("pi:get_available_models", json!({})).await?;
                rows = pi_models(data)?;
            }
            _ => {
                let data =
                    super::cursor::service_call(pipe, "cursor/list_available_models", json!({}))
                        .await?;
                for m in items(&data["models"]) {
                    let id = text(&m["value"]);
                    if id.is_empty() {
                        continue;
                    }
                    let effort = cursor::options_of(
                        &m["configOptions"],
                        SessionConfigOptionCategory::ThoughtLevel,
                    )
                    .map(levels)
                    .max_by_key(Vec::len)
                    .unwrap_or_default();
                    rows.push(tedr_protocol::Model {
                        id: id.into(),
                        name: m["name"].as_str().unwrap_or(id).into(),
                        reasoning: effort,
                    });
                }
            }
        }
        ensure!(!rows.is_empty(), "Agent 未返回模型目录");
        Ok(rows)
    }
}
