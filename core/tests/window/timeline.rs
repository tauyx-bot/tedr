use super::*;
use std::io::Read;
use tedr_core::{runtime::fresh, storage::Store};
use tedr_protocol::{endpoint::Endpoint, frame, wire};

fn pause(ms: u64) {
    sleep(Duration::from_millis(ms));
}
fn find_text<'a>(t: &'a V, needle: &str) -> Option<&'a V> {
    visible(t).find(|n| n["text"].as_str().is_some_and(|s| s.contains(needle)))
}
fn submit(w: &mut Window, text: &str) -> Result<()> {
    w.call("type", &["composer", text])?;
    w.call("key", &["Enter"])?;
    Ok(())
}
#[test]
#[ignore = "hidden GPUI"]
fn own_turn_and_completion() -> Result<()> {
    run(|w, root| {
        open(w, "own", 45)?;
        let prompt = "请整理本轮修改";
        submit(w, prompt)?;
        let t = w.wait(|t| {
            find_text(t, prompt).is_some_and(|n| {
                n["id"].as_str().unwrap().starts_with("user:")
                    && n["y"].as_f64().unwrap() <= y(t, "timeline").unwrap() + 40.
            })
        })?;
        let id = find_text(&t, prompt).unwrap()["id"].as_str().unwrap();
        let mut previous = None;
        let mut settled = 0;
        let t = w.wait(|t| {
            let current = y(t, id).ok();
            settled = if current.is_some() && previous == current {
                settled + 1
            } else {
                0
            };
            previous = current;
            settled >= 4
        })?;
        ensure!(
            find_text(&t, "短回复").is_none(),
            "prompt did not settle before reply"
        );
        let origin = y(&t, id)?;
        let top = y(&t, "timeline")?;
        ensure!(
            origin >= top - 2. && origin < top + 65.,
            "prompt {origin}, top {top}"
        );
        w.shot("submitted")?;
        std::fs::write(root.join("prompt-sampled"), b"ready")?;
        w.wait(|t| t["status"] == "working" && find_text(t, "短回复").is_some())?;
        pause(450);
        stable(origin, y(&w.call("tree", &[])?, id)?)?;
        w.shot("short")?;
        w.wait(|t| t["status"] == "idle")?;
        pause(350);
        stable(origin, y(&w.call("tree", &[])?, id)?)?;
        submit(w, "生成长回复")?;
        w.wait(|t| find_text(t, "最后一段").is_some())?;
        pause(400);
        w.call("scroll", &["timeline", "360"])?;
        pause(300);
        let tree = w.call("tree", &[])?;
        let anchor = visible(&tree)
            .find(|n| n["clipped"] != true && n["id"].as_str().unwrap().starts_with("block:"))
            .ok_or_else(|| anyhow::anyhow!("no visible block"))?;
        let key = anchor["id"].as_str().unwrap();
        w.wait(|t| t["status"] == "idle")?;
        pause(350);
        stable(y(&tree, key)?, y(&w.call("tree", &[])?, key)?)?;
        w.shot("detached")?;
        submit(w, "reject")?;
        pause(500);
        let failed = w.call("tree", &[])?;
        stable(y(&tree, key)?, y(&failed, key)?)?;
        ensure!(
            node(&failed, "composer").is_some_and(|n| n["text"] == "reject"),
            "failed draft lost"
        );
        Ok(())
    })
}
fn row(i: usize, kind: &str, text: impl AsRef<str>) -> V {
    json!({"id":format!("row-{i}"),"kind":kind,"text":text.as_ref()})
}
fn seed(root: &Path) -> Result<()> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
        let db=Store::open(root)?;
        let history=|n| (1..=n).map(|i|row(i,"assistant",format!("历史消息 {i}"))).collect::<Vec<_>>();
        let mut fold=vec![row(1,"user","查看这次修改"),row(2,"tool","src/main.rs"),row(3,"result","已读取文件"),row(4,"assistant",format!("```rust\n{}```","let value = 42;\n".repeat(32)))];
        fold.extend((5..40).map(|i|row(i,"assistant",format!("详情 {i}"))));
        let selection=["甲","乙","丙"].into_iter().enumerate().map(|(i,s)|row(i+1,"assistant",s.repeat(100))).collect();
        let reading=vec![row(1,"user","筛选以后，第二页为什么是空的？"),row(2,"assistant","筛选缩小了结果范围，列表却保留了之前的页码。先把页码重置为 **第一页**，再读取数据。"),row(3,"user","给我一个例子，再列出验证方法。"),row(4,"assistant","## 修改筛选条件\n\n把页码和筛选条件放在同一次更新里，避免中间状态触发重复请求。\n\n```ts\nconst query = { status, page: 1 };\nawait fetchOrders(query);\n```\n\n| 场景 | 预期结果 |\n| --- | --- |\n| 切换状态 | 从第一页加载 |\n| 返回上一页 | 保留筛选条件 |\n\n```sql\nSELECT * FROM orders WHERE status = ? LIMIT 20;\n```\n\n> 需要同时验证空结果和最后一页。")];
        let errors=vec![row(1,"user","检查配置文件"),row(2,"approval","是否允许读取项目中的配置文件？"),row(3,"question","使用开发环境还是测试环境？"),row(4,"error","配置文件读取失败：文件不存在。")];
        for (name,entries) in [("paged",history(300)),("fold",fold),("select",selection),("own",history(45)),("reading",reading),("errors",errors)]{
            let record=fresh(&json!({"agent":"codex","native":name,"title":name,"cwd":root,"updatedAt":1}));
            let key=record["id"].as_str().unwrap();
            db.put("sessions",key,&record).await?;
            db.upsert(key,entries).await?;
        }
        Ok(())
    })
}
fn inject(root: &Path, name: &str, entry: V) -> Result<()> {
    let ep: Endpoint = serde_json::from_slice(&std::fs::read(root.join("endpoint.json"))?)?;
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(ep.path)?;
    pipe.write_all(&frame(&json!({"method":"hello","token":ep.token})))?;
    pipe.write_all(&frame(&json!({"method":"testEntry","id":77,"data":{"sessionId":format!("local:codex:{name}"),"entry":entry}})))?;
    loop {
        let mut header = [0; wire::HEADER];
        pipe.read_exact(&mut header)?;
        let mut payload = vec![0; u32::from_le_bytes(header[5..].try_into()?) as usize];
        pipe.read_exact(&mut payload)?;
        let msg: V = serde_json::from_slice(&payload)?;
        if msg["id"] == 77 {
            ensure!(msg["data"] == true);
            return Ok(());
        }
    }
}
fn visible(t: &V) -> impl Iterator<Item = &V> {
    t["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["visible"] == true)
}
fn y(t: &V, id: &str) -> Result<f64> {
    node(t, id)
        .and_then(|n| n["y"].as_f64())
        .ok_or_else(|| anyhow::anyhow!("missing {id}"))
}
fn stable(a: f64, b: f64) -> Result<()> {
    ensure!((a - b).abs() <= 2., "anchor moved {a} -> {b}");
    Ok(())
}
fn top(w: &mut Window) -> Result<(usize, f64, u64)> {
    pause(180);
    let t = w.call("tree", &[])?;
    let n = visible(&t)
        .find(|n| n["clipped"] != true && n["id"].as_str().unwrap().starts_with("assistant:row-"))
        .ok_or_else(|| anyhow::anyhow!("missing top"))?;
    Ok((
        n["id"].as_str().unwrap()[14..].parse()?,
        n["y"].as_f64().unwrap(),
        t["timelineRows"].as_u64().unwrap(),
    ))
}
fn same(w: &mut Window, a: (usize, f64, u64)) -> Result<()> {
    let b = top(w)?;
    ensure!(a.0 == b.0, "row changed {a:?} -> {b:?}");
    stable(a.1, b.1)
}
fn open(w: &mut Window, name: &str, last: usize) -> Result<()> {
    w.click(&format!("session:local:local:codex:{name}"))?;
    w.wait(|t| node(t, &format!("assistant:row-{last}")).is_some())?;
    pause(350);
    Ok(())
}

#[test]
#[ignore = "hidden GPUI"]
fn settings_readonly() -> Result<()> {
    run(|w, _| {
        open(w, "own", 45)?;
        w.call("type", &["composer", "设置之前的草稿"])?;
        w.click("settings")?;
        w.wait(|t| node(t, "settings-tab:2").is_some())?;
        w.shot("settings")?;
        w.click("settings-tab:1")?;
        w.shot("machines")?;
        w.click("machine-add")?;
        w.wait(|t| node(t, "host-alias").is_some())?;
        w.shot("add-machine")?;
        w.click("settings-tab:2")?;
        w.click("enabled-codex")?;
        w.wait(|t| node(t, "enabled-codex").is_some_and(|n| n["selected"] == false))?;
        w.shot("agents")?;
        w.click("settings-back")?;
        w.wait(|t| {
            node(t, "agent-readonly").is_some()
                && node(t, "composer").is_none()
                && node(t, "assistant:row-45").is_some()
        })?;
        w.shot("readonly")?;
        w.click("settings")?;
        w.click("settings-tab:2")?;
        w.click("enabled-codex")?;
        w.click("settings-back")?;
        w.wait(|t| node(t, "composer").is_some_and(|n| n["text"] == "设置之前的草稿"))?;
        Ok(())
    })
}
fn run(test: fn(&mut Window, &Path) -> Result<()>) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    seed(root)?;
    let _backend = spawn(root, false)?;
    for _ in 0..100 {
        if root.join("endpoint.json").exists() {
            break;
        }
        pause(25);
    }
    let mut w = Window::new(root)?;
    let result = test(&mut w, root);
    if result.is_err() {
        let _ = w.shot("timeline-failure");
    }
    result
}
#[test]
#[ignore = "hidden GPUI"]
fn reading_and_questions() -> Result<()> {
    run(|w, _| {
        w.click("session:local:local:codex:reading")?;
        w.wait(|t| find_text(t, "最后一页").is_some())?;
        pause(400);
        w.shot("reading-review")?;
        w.call("scroll", &["timeline", "1200"])?;
        pause(300);
        w.shot("conversation")?;
        w.click("session:local:local:codex:errors")?;
        w.wait(|t| find_text(t, "文件不存在").is_some())?;
        pause(300);
        w.shot("error-review")?;
        open(w, "own", 45)?;
        submit(w, "approval")?;
        w.wait(|t| {
            t["status"] == "working" && node(t, "composer").is_some_and(|n| n["text"] == "")
        })?;
        w.call("type", &["composer", "未提交的草稿"])?;
        let approval = w.wait(|t| node(t, "choice:1").is_some())?;
        ensure!(
            node(&approval, "approval-panel").is_some() && node(&approval, "composer").is_none()
        );
        pause(500);
        w.shot("approval")?;
        w.click("choice:1")?;
        w.wait(|t| {
            t["status"] == "idle"
                && node(t, "composer")
                    .is_some_and(|n| n["text"] == "未提交的草稿" && n["focused"] == true)
        })?;
        w.call("key", &["Ctrl+A"])?;
        submit(w, "patch-approval")?;
        w.wait(|t| node(t, "approval-panel").is_some())?;
        pause(400);
        w.shot("file-approval")?;
        w.click("choice:1")?;
        w.wait(|t| t["status"] == "idle")?;
        submit(w, "question")?;
        w.click("question-option:0")?;
        w.click("question-next")?;
        w.click("question-option:0")?;
        w.click("question-option:1")?;
        w.shot("question-multi")?;
        w.click("question-next")?;
        let panel = w.wait(|t| node(t, "question-text").is_some())?;
        ensure!(node(&panel, "question-panel").is_some() && node(&panel, "composer").is_none());
        w.call("type", &["question-text", "本地验证"])?;
        w.shot("question-text")?;
        w.click("question-next")?;
        w.wait(|t| find_text(t, "已收到三项回答").is_some() && t["status"] == "idle")?;
        Ok(())
    })
}
#[test]
#[ignore = "hidden GPUI"]
fn history_and_follow() -> Result<()> {
    run(|w, root| {
        open(w, "paged", 300)?;
        let mut last = top(w)?;
        let mut pages = 0;
        for _ in 0..45 {
            if last.0 == 1 {
                break;
            }
            w.call("scroll", &["timeline", "1200"])?;
            let cur = top(w)?;
            ensure!(cur.0 < last.0, "upward scroll {last:?} -> {cur:?}");
            if cur.2 > last.2 {
                pages += 1;
                same(w, cur)?;
                w.click("new-session")?;
                w.click("session:local:local:codex:paged")?;
                w.wait(|t| node(t, &format!("assistant:row-{}", cur.0)).is_some())?;
                same(w, cur)?;
            }
            last = cur;
        }
        ensure!(last.0 == 1 && pages > 0, "last={last:?}, pages={pages}");
        for text in ["开始", "开始更新", "开始更新\n\n第二段"] {
            inject(root, "paged", row(301, "assistant", text))?;
            same(w, last)?;
        }
        w.shot("history")?;
        let mut photo = row(5, "image", "图片");
        let frame = w.call("screenshot", &[])?;
        photo["image"] = json!(format!(
            "data:image/png;base64,{}",
            frame["png"].as_str().unwrap()
        ));
        inject(root, "paged", photo)?;
        w.wait(|t| node(t, "image:row-5").is_some())?;
        same(w, last)?;
        w.shot("image-anchor")?;
        w.call("hover", &["scrollbar:0.025"])?;
        pause(180);
        w.call("drag", &["scrollbar:0.025", "scrollbar:0.5"])?;
        let moved = top(w)?;
        ensure!((2..280).contains(&moved.0), "drag {moved:?}");
        w.click("timeline-bottom")?;
        w.wait(|t| node(t, "assistant:row-301").is_some())?;
        let mut text = String::from("开始更新\n\n第二段");
        for i in 1..=4 {
            let part = format!("第 {i} 段内容");
            text += &format!("\n\n{part}");
            inject(root, "paged", row(301, "assistant", &text))?;
            w.wait(|t| visible(t).any(|n| n["text"].as_str().unwrap_or_default().contains(&part)))?;
        }
        let mut live = row(301, "assistant", &text);
        live["status"] = json!("working");
        inject(root, "paged", live.clone())?;
        w.wait(|t| t["status"] == "working")?;
        let mut positions = vec![];
        for _ in 0..15 {
            pause(100);
            let t = w.call("tree", &[])?;
            let tail = visible(&t)
                .find(|n| {
                    n["text"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("第 4 段内容")
                })
                .ok_or_else(|| anyhow::anyhow!("tail lost"))?;
            positions.push(tail["y"].as_f64().unwrap());
        }
        ensure!(
            positions.windows(2).all(|p| p[1] <= p[0] + 2.),
            "{positions:?}"
        );
        stable(positions[14], positions[12])?;
        live["status"] = json!("idle");
        inject(root, "paged", live)?;
        w.wait(|t| t["status"] == "idle")?;
        pause(350);
        let tree = w.call("tree", &[])?;
        let tail = find_text(&tree, "第 4 段内容")
            .ok_or_else(|| anyhow::anyhow!("completion lost tail"))?;
        stable(positions[14], tail["y"].as_f64().unwrap())?;
        w.shot("bottom")
    })
}
#[test]
#[ignore = "hidden GPUI"]
fn selection_and_folding() -> Result<()> {
    run(|w, _| {
        open(w, "select", 3)?;
        w.call("drag", &["assistant:row-1", "assistant:row-3"])?;
        let selected = w.wait(|t| {
            t["selection"]
                .as_str()
                .unwrap_or_default()
                .contains(&"乙".repeat(100))
        })?;
        assert_eq!(
            w.call("copy-selection", &[])?["text"],
            selected["selection"]
        );
        w.shot("selection")?;
        open(w, "fold", 39)?;
        for _ in 0..10 {
            if node(&w.call("tree", &[])?, "user:row-1").is_some() {
                break;
            }
            w.call("scroll", &["timeline", "1200"])?;
            pause(150);
        }
        let origin = y(&w.call("tree", &[])?, "user:row-1")?;
        for id in ["process:row-2", "toggle:row-2", "process:row-2"] {
            w.click(id)?;
            pause(200);
            stable(origin, y(&w.call("tree", &[])?, "user:row-1")?)?;
        }
        w.click("process:row-2")?;
        w.click("collapse:row-2")?;
        w.wait(|t| node(t, "collapse:row-2").is_none())?;
        for _ in 0..8 {
            if node(&w.call("tree", &[])?, "cm:row-4:0").is_some() {
                break;
            }
            w.call("scroll", &["timeline", "-160"])?;
            pause(150);
        }
        let code = y(&w.call("tree", &[])?, "assistant:row-4")?;
        w.click("cm:row-4:0")?;
        pause(250);
        stable(code, y(&w.call("tree", &[])?, "assistant:row-4")?)?;
        w.shot("fold-review")
    })
}
