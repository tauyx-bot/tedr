//! Adapted from Orca bab3c9a4: rpc-model-options, cursor-model-catalog and listCodexModelPages.
use super::*;
use std::collections::HashSet;

fn levels(option:&V)->Vec<String>{
    items(&option["options"]).iter().flat_map(|v|v["options"].as_array().map(Vec::as_slice).unwrap_or(std::slice::from_ref(v))).filter_map(|x|x["value"].as_str().map(str::to_owned)).collect()
}
pub fn pi_levels(m:&V)->Vec<&'static str>{
    if m["reasoning"]!=true{return vec![]}
    ["off","minimal","low","medium","high","xhigh","max"].into_iter().filter(|k|{
        match m["thinkingLevelMap"].get(k){Some(v)=>!v.is_null(),None=>!matches!(*k,"max"|"xhigh")}
    }).collect()
}
impl Agent{
    pub async fn models(kind:&str,pipe:&Pipe)->Result<Vec<V>>{
        let mut rows=vec![];
        match kind{
            "codex"=>{
                let mut cursor=V::Null;let mut seen=HashSet::new();
                for _ in 0..20{
                    let page=pipe.call("model/list",json!({"limit":100,"includeHidden":false,"cursor":cursor})).await?;
                    for m in items(&page["data"]){
                        let id=m["model"].as_str().unwrap_or(text(&m["id"]));
                        if id.is_empty()||m["hidden"]==true||!seen.insert(id.to_string()){continue;}
                        let efforts=items(&m["supportedReasoningEfforts"]).iter().filter_map(|e|e["reasoningEffort"].as_str().or(e.as_str())).collect::<Vec<_>>();
                        rows.push(json!({"id":id,"name":m["displayName"].as_str().unwrap_or(id),"reasoning":efforts}));
                    }
                    cursor=page["nextCursor"].clone();if cursor.is_null(){break;}
                }
                ensure!(cursor.is_null(),"目录不完整");
            },
            "pi"=>{
                let data=pipe.call("pi:get_available_models",json!({})).await?;
                for m in items(&data["models"]){
                    let (p,id)=(text(&m["provider"]),text(&m["id"]));if p.is_empty()||id.is_empty(){continue;}
                    rows.push(json!({"id":format!("{p}/{id}"),"name":format!("{} · {p}",m["name"].as_str().unwrap_or(id)),"reasoning":pi_levels(m)}));
                }
            },
            _=>{
                let data=pipe.call("cursor/list_available_models",json!({})).await?;
                for m in items(&data["models"]){
                    let id=text(&m["value"]);if id.is_empty(){continue;}
                    let effort=items(&m["configOptions"]).iter().filter(|o|o["category"]=="thought_level").map(levels).max_by_key(Vec::len).unwrap_or_default();
                    rows.push(json!({"id":id,"name":m["name"].as_str().unwrap_or(id),"reasoning":effort}));
                }
            }
        }
        ensure!(!rows.is_empty(),"Agent 未返回模型目录");Ok(rows)
    }
}
