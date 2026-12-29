#![cfg(all(feature = "automation", windows))]
use anyhow::{Result, bail, ensure};
use base64::Engine;
use serde_json::{Value as V, json};
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};
#[cfg(feature = "isolated-history")]
#[path = "window/real.rs"]
mod real;
#[path = "window/timeline.rs"]
mod timeline;

struct Owned(Child);
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn spawn(root: &Path, desktop: bool) -> Result<Owned> {
    ensure!(
        std::env::var("TEDR_NATIVE_UI_TEST").as_deref() == Ok("1"),
        "Native UI tests require a dedicated desktop. Use cargo test -p tedr headless."
    );
    let mut path = Path::new(env!("CARGO_BIN_EXE_tedr-core")).to_owned();
    if desktop {
        path.set_file_name("tedr.exe");
    }
    Ok(Owned(
        Command::new(path)
            .env_remove("TEDR_TEST_MAGPIE_KEY")
            .arg("--automation")
            .env("TEDR_RUST_HOME", root)
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?,
    ))
}
struct Window {
    child: Owned,
    out: BufReader<ChildStdout>,
}
fn node<'a>(tree: &'a V, id: &str) -> Option<&'a V> {
    tree["nodes"]
        .as_array()?
        .iter()
        .find(|n| n["id"] == id && n["visible"] == true)
}
impl Window {
    fn new(root: &Path) -> Result<Self> {
        let mut child = spawn(root, true)?;
        let out = BufReader::new(child.0.stdout.take().unwrap());
        let mut w = Self { child, out };
        let t = w.wait(|t| t["link"] == "live")?;
        assert_eq!(
            t["width"].as_f64().unwrap() * t["scale"].as_f64().unwrap(),
            if std::env::var_os("TEDR_TEST_DEFAULT_WINDOW").is_some() {
                1800.
            } else {
                1920.
            }
        );
        assert_eq!(t["scale"], 1.5);
        assert_eq!(t["theme"], "light");
        Ok(w)
    }
    fn call(&mut self, cmd: &str, args: &[&str]) -> Result<V> {
        let input = self.child.0.stdin.as_mut().unwrap();
        writeln!(input, "{}", json!({"cmd":cmd,"args":args}))?;
        input.flush()?;
        let mut line = String::new();
        ensure!(self.out.read_line(&mut line)? > 0, "desktop exited");
        let mut result: V = serde_json::from_str(&line)?;
        ensure!(result["ok"] == true, "{cmd} {args:?}: {result}");
        Ok(result["data"].take())
    }
    #[track_caller]
    fn wait(&mut self, mut pred: impl FnMut(&V) -> bool) -> Result<V> {
        let started = Instant::now();
        loop {
            let t = self.call("tree", &[])?;
            if pred(&t) {
                return Ok(t);
            }
            if started.elapsed() > Duration::from_secs(7) {
                bail!(
                    "condition timeout at {}: rows={} reading={:?} {}",
                    std::panic::Location::caller(),
                    t["timelineRows"],
                    self.call("reading", &[]),
                    t["nodes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|n| n["visible"] == true)
                        .map(|n| format!(
                            "{}:{}",
                            n["id"],
                            n["text"]
                                .as_str()
                                .unwrap_or_default()
                                .chars()
                                .take(36)
                                .collect::<String>()
                        ))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
            sleep(Duration::from_millis(35));
        }
    }
    #[track_caller]
    fn click(&mut self, id: &str) -> Result<()> {
        self.wait(|t| node(t, id).is_some())?;
        self.call("click", &[id])?;
        Ok(())
    }
    fn quote_answer(&mut self, answer: &str) -> Result<(String, String)> {
        ensure!(
            node(&self.call("tree", &[])?, "composer").is_some_and(|n| n["text"] == ""),
            "unexpected draft before typing"
        );
        self.call("type", &["composer", "保留草稿"])?;
        let target = |t: &V| {
            t["nodes"].as_array()?.iter().find_map(|n| {
                let id = n["id"].as_str()?.strip_prefix("assistant:")?;
                (n["text"] == answer).then(|| id.to_owned())
            })
        };
        let tree = self.wait(|t| target(t).is_some())?;
        let id = target(&tree).unwrap();
        ensure!(
            node(&tree, "composer").is_some_and(|n| n["text"] == "保留草稿"),
            "draft changed before quote"
        );
        self.call("right-click", &[&format!("assistant:{id}")])?;
        for key in ["Down", "Down", "Enter"] {
            self.call("key", &[key])?;
        }
        let expected = format!("保留草稿\n\n> {answer}\n\n");
        self.wait(|t| {
            node(t, "composer").is_some_and(|n| n["text"] == expected && n["focused"] == true)
        })?;
        Ok((id, expected))
    }
    fn quote_and_retry(&mut self, prompt: &str) -> Result<String> {
        let answer = format!("模拟回复 42：{prompt}");
        let (id, draft) = self.quote_answer(&answer)?;
        sleep(Duration::from_millis(350));
        self.shot("quoted-answer")?;
        self.call("right-click", &[&format!("assistant:{id}")])?;
        for key in ["Down", "Down", "Down", "Enter"] {
            self.call("key", &[key])?;
        }
        self.wait(|t| {
            let nodes = t["nodes"].as_array().unwrap();
            node(t, "composer").is_some_and(|n| n["text"] == draft)
                && nodes.iter().any(|n| {
                    n["text"] == prompt && n["id"].as_str().is_some_and(|s| s.starts_with("user:"))
                })
                && nodes.iter().any(|n| {
                    n["text"] == answer
                        && n["id"]
                            .as_str()
                            .and_then(|s| s.strip_prefix("assistant:"))
                            .is_some_and(|next| next != id)
                })
        })?;
        Ok(draft)
    }
    fn steer_queued(&mut self, agent: &str) -> Result<()> {
        for text in ["wait-steer", "follow"] {
            self.click("composer")?;
            self.call("key", &["Ctrl+A"])?;
            self.call("type", &["composer", text])?;
            self.call("key", &["Enter"])?;
            if text == "wait-steer" {
                self.wait(|t| {
                    t["nodes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|n| n["text"] == "before")
                })?;
            }
        }
        let button = |t: &V| {
            t["nodes"].as_array()?.iter().find_map(|n| {
                let id = n["id"].as_str()?;
                (n["visible"] == true && id.starts_with("steer:")).then(|| id.to_owned())
            })
        };
        let tree = self.wait(|t| button(t).is_some())?;
        self.click(&button(&tree).unwrap())?;
        self.wait(|t| {
            let mut messages = t["nodes"].as_array().unwrap().iter().filter(|n| {
                n["visible"] == true
                    && n["id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with("user:") || id.starts_with("assistant:"))
            });
            t["status"] == "idle"
                && node(t, "queue").is_none()
                && ["wait-steer", "before", "follow", "after"]
                    .iter()
                    .all(|text| messages.any(|n| n["text"] == *text))
        })?;
        self.shot(&format!("steer-live-{agent}"))
    }
    fn preview_image(&mut self, id: &str) -> Result<()> {
        self.click(id)?;
        self.wait(|t| node(t, "image-viewer").is_some())?;
        self.call("key", &["Escape"])?;
        self.wait(|t| node(t, "image-viewer").is_none())?;
        Ok(())
    }
    fn shot(&mut self, name: &str) -> Result<()> {
        let v = self.call("screenshot", &[])?;
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.test-artifacts/rust-ui");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join(format!("{name}.png")),
            base64::engine::general_purpose::STANDARD.decode(v["png"].as_str().unwrap())?,
        )?;
        Ok(())
    }
}
#[test]
#[ignore = "requires cargo build -p tedr -p tedr-core --features automation"]
fn first_send_failure_restores_draft() -> Result<()> {
    let (_dir, _backend, mut w) = first_send_window()?;
    w.call("type", &["composer", "reject"])?;
    w.call("key", &["Enter"])?;
    w.wait(|t| {
        node(t, "composer").is_some_and(|n| n["text"] == "reject")
            && node(t, "welcome").is_some()
            && t["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["text"].as_str().is_some_and(|s| s.contains("启动失败")))
    })?;
    Ok(())
}

#[test]
#[ignore = "hidden GPUI"]
fn first_send_does_not_reopen_after_navigation() -> Result<()> {
    let (dir, _backend, mut w) = first_send_window()?;
    w.call("type", &["composer", "hold-first-send"])?;
    w.call("key", &["Enter"])?;
    w.wait(|t| node(t, "timeline").is_some())?;
    w.click("new-session")?;
    w.wait(|t| node(t, "welcome").is_some())?;
    w.call("type", &["composer", "next draft"])?;
    std::fs::write(dir.path().join("release-first-send"), [])?;
    w.wait(|t| {
        node(t, "welcome").is_some()
            && node(t, "composer").is_some_and(|n| n["text"] == "next draft")
            && t["nodes"].as_array().unwrap().iter().any(|n| {
                n["id"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("project-session:"))
            })
    })?;
    Ok(())
}

#[test]
#[ignore = "hidden GPUI"]
fn first_send_uses_one_timeline() -> Result<()> {
    let (dir, _backend, mut w) = first_send_window()?;
    w.call("type", &["composer", "hold-first-send"])?;
    w.call("key", &["Enter"])?;
    let pending = |t: &V| {
        node(t, "timeline").is_some()
            && node(t, "welcome").is_none()
            && node(t, "composer").is_some_and(|n| n["text"] == "")
            && t["nodes"].as_array().unwrap().iter().any(|n| {
                n["id"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("user:local-prompt:"))
            })
    };
    w.wait(pending)?;
    sleep(Duration::from_millis(600));
    ensure!(pending(&w.call("tree", &[])?));
    w.shot("first-send")?;
    std::fs::write(dir.path().join("release-first-send"), [])?;
    w.wait(|t| {
        let nodes = t["nodes"].as_array().unwrap();
        let count = |prefix: &str| {
            nodes
                .iter()
                .filter(|n| n["id"].as_str().is_some_and(|s| s.starts_with(prefix)))
                .count()
        };
        count("user:") == 1
            && count("user:local-prompt:") == 0
            && count("assistant:") > 0
            && count("session:") == 0
            && count("project-session:") == 1
    })?;
    Ok(())
}

#[test]
#[ignore = "hidden GPUI"]
fn claude_desktop_workflow() -> Result<()> {
    let (_dir, _core, mut w) = first_send_window()?;
    w.click("agent-trigger")?;
    let menu = w.wait(|t| node(t, "agent-claude").is_some())?;
    for name in ["codex", "pi", "cursor", "claude"] {
        ensure!(node(&menu, &format!("agent-{name}")).is_some());
    }
    w.shot("claude-agents")?;
    w.click("agent-claude")?;
    w.wait(|t| node(t, "agent-trigger").is_some_and(|n| n["text"] == "Claude Code"))?;
    w.click("model-trigger")?;
    w.wait(|t| node(t, "model-option:0").is_some_and(|n| n["text"] == "mock/claude"))?;
    w.shot("claude-models")?;
    w.click("model-option:0")?;
    w.call("key", &["Escape"])?;
    w.call("type", &["composer", "parallel-tools"])?;
    w.click("run-submit")?;
    w.wait(|t| {
        node(t, "send").is_some()
            && t["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["text"] == "Mock answer")
    })?;
    for (width, height) in [(1800, 1170), (1920, 1182), (2560, 1334), (1050, 690)] {
        w.call("restore-size", &[&width.to_string(), &height.to_string()])?;
        w.wait(|t| {
            (t["width"].as_f64().unwrap() * 1.5 - width as f64).abs() < 1.
                && (t["height"].as_f64().unwrap() * 1.5 - height as f64).abs() < 1.
                && node(t, "send").is_some()
        })?;
        w.shot(&format!("claude-tools-{width}"))?;
    }
    w.call("restore-size", &["1920", "1182"])?;
    w.call("type", &["composer", "mcp-form"])?;
    w.call("key", &["Enter"])?;
    w.wait(|t| node(t, "question-text").is_some())?;
    w.call("type", &["question-text", "3"])?;
    w.shot("claude-form")?;
    w.click("question-next")?;
    w.wait(|t| {
        node(t, "send").is_some()
            && t["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["text"] == "typed form received")
    })?;
    w.click("attach-trigger")?;
    w.click("plan-mode")?;
    w.wait(|t| node(t, "plan-mode").is_none() && node(t, "send").is_some())?;
    w.call("type", &["composer", "review-plan"])?;
    w.call("key", &["Enter"])?;
    w.wait(|t| node(t, "choice:0").is_some())?;
    w.shot("claude-plan")?;
    w.click("choice:0")?;
    w.wait(|t| node(t, "approval-path:0").is_some_and(|n| n["text"] == "file.txt"))?;
    w.shot("claude-edit")?;
    w.click("choice:1")?;
    w.wait(|t| node(t, "approval-panel").is_none() && node(t, "send").is_some())?;
    Ok(())
}

fn first_send_window() -> Result<(tempfile::TempDir, Owned, Window)> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let _backend = spawn(root, false)?;
    for _ in 0..100 {
        if root.join("endpoint.json").exists() {
            break;
        }
        sleep(Duration::from_millis(25));
    }
    let mut w = Window::new(root)?;
    w.click("add-project")?;
    w.call("type", &["nav-input", root.to_str().unwrap()])?;
    w.click("edit-accept")?;
    w.wait(|t| {
        node(t, "nav-input").is_none()
            && t["nodes"].as_array().unwrap().iter().any(|n| {
                n["id"]
                    .as_str()
                    .is_some_and(|v| v.starts_with("project:local:"))
            })
    })?;
    w.click("new-session")?;
    w.click("model-trigger")?;
    w.click("model-option:0")?;
    w.wait(|t| node(t, "choose-model").is_some())?;
    w.call("key", &["Escape"])?;
    w.wait(|t| {
        node(t, "composer").is_some_and(|n| n["focused"] == true)
            && node(t, "model-trigger").is_some_and(|n| n["text"] == "Fixture Codex")
    })?;
    Ok((dir, _backend, w))
}

#[test]
#[ignore = "hidden GPUI"]
fn first_send_waits_for_ime_commit() -> Result<()> {
    let (_dir, _backend, mut w) = first_send_window()?;
    let disabled = w.call("screenshot", &["run-submit"])?;
    w.call("compose", &["ceshi"])?;
    ensure!(w.call("screenshot", &["run-submit"])?["png"] == disabled["png"]);
    w.click("run-submit")?;
    w.call("ime-key", &["Enter"])?;
    let t = w.call("tree", &[])?;
    ensure!(
        node(&t, "composer").is_some_and(|n| n["text"] == "ceshi")
            && node(&t, "run-submit").is_some()
    );
    w.call("type", &["composer", "测试"])?;
    ensure!(w.call("screenshot", &["run-submit"])?["png"] != disabled["png"]);
    w.click("run-submit")?;
    let t = w.wait(|t| {
        t["nodes"].as_array().unwrap().iter().any(|n| {
            n["text"]
                .as_str()
                .is_some_and(|s| s.contains("模拟回复 42"))
        })
    })?;
    let sent = t["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["id"].as_str().is_some_and(|id| id.starts_with("user:")))
        .map(|n| &n["text"])
        .collect::<Vec<_>>();
    ensure!(
        sent.len() == 1 && sent[0] == "测试",
        "unexpected send: {sent:?}"
    );
    Ok(())
}

#[test]
#[ignore = "hidden GPUI"]
fn fast_stream_is_shown_as_it_arrives() -> Result<()> {
    let (_dir, _backend, mut w) = first_send_window()?;
    w.call("type", &["composer", "flood 600"])?;
    w.call("key", &["Enter"])?;
    let start = Instant::now();
    let (mut working, mut done, mut shown) = (false, None, None);
    while shown.is_none() || done.is_none() {
        ensure!(
            start.elapsed() < Duration::from_secs(40),
            "not finished: {done:?} {shown:?}"
        );
        let t = w.call("tree", &[])?;
        let stop = node(&t, "interrupt").is_some();
        working |= stop;
        if working && !stop && done.is_none() {
            done = Some(start.elapsed());
        }
        if shown.is_none()
            && t["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["text"].as_str().is_some_and(|s| s.contains("FLOOD-END")))
        {
            shown = Some(start.elapsed());
        }
        sleep(Duration::from_millis(20));
    }
    let late = shown.unwrap().saturating_sub(done.unwrap());
    eprintln!("stream done {done:?}, shown {shown:?}");
    ensure!(late < Duration::from_millis(500), "text trails by {late:?}");
    w.shot("fast-stream")?;
    Ok(())
}
#[test]
#[ignore = "requires cargo build -p tedr -p tedr-core --features automation"]
fn hidden_gpui() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let _backend = spawn(root, false)?;
    for _ in 0..100 {
        if root.join("endpoint.json").exists() {
            break;
        }
        sleep(Duration::from_millis(25));
    }
    let mut w = Window::new(root)?;
    w.shot("empty-home")?;
    w.click("add-project")?;
    w.shot("create-project")?;
    w.call("type", &["nav-input", root.to_str().unwrap()])?;
    w.click("edit-accept")?;
    w.wait(|t| {
        node(t, "nav-input").is_none()
            && t["nodes"].as_array().unwrap().iter().any(|n| {
                n["id"]
                    .as_str()
                    .is_some_and(|v| v.starts_with("project:local:"))
            })
    })?;
    let project = w.call("tree", &[])?["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["id"].as_str())
        .find(|s| s.starts_with("project:local:"))
        .unwrap()
        .to_owned();
    w.call("right-click", &[&project])?;
    sleep(Duration::from_millis(250));
    w.shot("project-menu")?;
    w.call("key", &["R"])?;
    w.wait(|t| node(t, "nav-input").is_some())?;
    w.call("key", &["Escape"])?;
    w.wait(|t| node(t, "nav-input").is_none())?;
    for (agent, effort) in [("codex", "effort:1"), ("pi", "effort:4")] {
        w.click("new-session")?;
        w.click("agent-trigger")?;
        w.click(&format!("agent-{agent}"))?;
        w.wait(|t| {
            node(t, "agent-trigger").is_some_and(|n| {
                n["text"]
                    .as_str()
                    .is_some_and(|label| label.eq_ignore_ascii_case(agent))
            }) && node(t, "agent-pi").is_none()
        })?;
        w.click("model-trigger")?;
        w.wait(|t| node(t, "model-option:0").is_some())?;
        w.shot(&format!("models-{agent}"))?;
        if agent == "codex" {
            w.wait(|t| node(t, "model-option:1").is_some())?;
            w.call("key", &["Down"])?;
            w.call("key", &["Enter"])?;
            w.wait(|t| {
                node(t, "model-trigger")
                    .is_some_and(|n| n["text"].as_str().unwrap_or_default().contains("Very Long"))
            })?;
            w.shot("long-name")?;
            w.click("choose-model")?;
            w.call("type", &["model-input", "fixture"])?;
            w.call("key", &["Enter"])?;
            w.wait(|t| {
                node(t, "choose-model").is_some()
                    && node(t, "model-trigger").is_some_and(|n| n["text"] == "Fixture Codex")
            })?;
        } else {
            w.click("model-option:0")?;
        }
        w.wait(|t| node(t, effort).is_some())?;
        w.shot(&format!("effort-{agent}"))?;
        if agent == "pi" {
            for (width, height) in [(1050, 690), (1800, 1170), (2560, 1334), (1920, 1182)] {
                w.call("restore-size", &[&width.to_string(), &height.to_string()])?;
                w.wait(|t| {
                    (t["width"].as_f64().unwrap() * 1.5 - width as f64).abs() < 1.
                        && node(t, "choose-model").is_some_and(|n| n["clipped"] == false)
                })?;
                w.shot(&format!("panel-{width}"))?;
                let t = w.call("tree", &[])?;
                let project = node(&t, "composer-project").unwrap();
                ensure!(
                    project["width"].as_f64().unwrap() >= 60.,
                    "project squeezed: {}",
                    project["width"]
                );
                let trigger = node(&t, "model-trigger").unwrap();
                ensure!(
                    node(&t, "choose-model").unwrap()["y"].as_f64() > trigger["y"].as_f64(),
                    "home panel over editor"
                );
            }
            w.call("key", &["Left"])?;
            ensure!(
                node(&w.call("tree", &[])?, "effort:0").is_some_and(|n| n["selected"] == true),
                "unknown left must start at first level"
            );
            w.call("key", &["Right"])?;
            w.wait(|t| node(t, "effort:1").is_some_and(|n| n["selected"] == true))?;
        }
        if agent == "codex" {
            w.call("key", &["Right"])?;
            w.call("key", &["Right"])?;
            w.shot("effort-preview")?;
            w.call("key", &["Enter"])?;
        } else {
            w.click(effort)?;
        }
        w.wait(|t| {
            node(t, effort).is_some()
                && node(t, "effort-trigger").is_some_and(|n| n["text"] == "high")
        })?;
        w.call("key", &["Escape"])?;
        if agent == "pi" {
            w.click("model-trigger")?;
            w.wait(|t| node(t, "effort:4").is_some())?;
            w.call("key", &["Left"])?;
            w.wait(|t| node(t, "effort:3").is_some_and(|n| n["selected"] == true))?;
            w.call("key", &["Escape"])?;
            w.wait(|t| {
                node(t, "effort:3").is_none()
                    && node(t, "effort-trigger").is_some_and(|n| n["text"] == "high")
            })?;
            w.click("model-trigger")?;
            w.wait(|t| node(t, "effort:4").is_some())?;
            w.call("drag", &["effort:4", "effort:2"])?;
            w.wait(|t| {
                node(t, "effort:2").is_some()
                    && node(t, "effort-trigger").is_some_and(|n| n["text"] == "low")
            })?;
            w.call("key", &["Escape"])?;
        }
        w.call("type", &["composer", "x"])?;
        let start = Instant::now();
        w.call("click", &["model-trigger"])?;
        w.wait(|t| node(t, "choose-model").is_some())?;
        eprintln!("{agent} cached panel visible: {:?}", start.elapsed());
        w.click("choose-model")?;
        w.wait(|t| node(t, "model-input").is_some())?;
        w.call("key", &["Escape"])?;
        w.wait(|t| node(t, "choose-model").is_some())?;
        w.call("key", &["Escape"])?;
        w.wait(|t| node(t, "composer").is_some_and(|n| n["focused"] == true))?;
        w.call("key", &["Backspace"])?;
        w.wait(|t| node(t, "composer").is_some_and(|n| n["text"] == ""))?;
        w.call("type", &["composer", &format!("{agent} 中文测试")])?;
        w.call("key", &["Enter"])?;
        w.wait(|t| {
            t["nodes"].as_array().unwrap().iter().any(|n| {
                n["text"]
                    .as_str()
                    .is_some_and(|s| s.contains("模拟回复 42"))
            })
        })?;
        w.shot(agent)?;
        let draft = w.quote_and_retry(&format!("{agent} 中文测试"))?;
        sleep(Duration::from_millis(300));
        drop(w);
        w = Window::new(root)?;
        w.wait(|t| {
            node(t, "composer").is_some_and(|n| n["text"] == draft) && node(t, "send").is_some()
        })?;
        w.steer_queued(agent)?;
    }
    w.wait(|t| {
        t["nodes"].as_array().unwrap().iter().any(|n| {
            n["visible"] == true
                && n["text"]
                    .as_str()
                    .is_some_and(|s| s.contains("模拟回复 42"))
        })
    })?;
    w.shot("restored")?;
    w.call("key", &["Ctrl+K"])?;
    w.wait(|t| node(t, "nav-input").is_some())?;
    w.call("type", &["nav-input", "codex"])?;
    w.wait(|t| node(t, "search-result:0").is_some())?;
    w.shot("search")?;
    w.call("key", &["Enter"])?;
    w.wait(|t| {
        node(t, "nav-input").is_none()
            && node(t, "model-trigger").is_some_and(|n| n["text"] == "Fixture Codex")
    })?;
    w.click("new-session")?;
    w.click("agent-trigger")?;
    w.click("agent-cursor")?;
    w.wait(|t| node(t, "agent-trigger").is_some_and(|n| n["text"] == "Cursor"))?;
    w.click("model-trigger")?;
    w.click("model-option:0")?;
    w.wait(|t| node(t, "model-trigger").is_some_and(|n| n["text"] == "Fixture Cursor"))?;
    w.wait(|t| node(t, "choose-model").is_some() && node(t, "effort:0").is_none())?;
    w.click("composer")?;
    w.wait(|t| node(t, "choose-model").is_none())?;
    w.call("type", &["composer", "Cursor 新聊天"])?;
    w.call("hover", &["agent-trigger"])?;
    sleep(Duration::from_millis(200));
    w.shot("cursor-ready")?;
    w.call("key", &["Enter"])?;
    w.wait(|t| {
        node(t, "send").is_some()
            && t["nodes"].as_array().unwrap().iter().any(|n| {
                n["text"]
                    .as_str()
                    .is_some_and(|s| s.contains("模拟回复 42"))
            })
    })?;
    w.shot("cursor-sidebar")?;
    let draft = w.quote_and_retry("Cursor 新聊天")?;
    sleep(Duration::from_millis(300));
    drop(w);
    w = Window::new(root)?;
    w.wait(|t| {
        node(t, "send").is_some()
            && node(t, "composer").is_some_and(|n| n["text"] == draft)
            && node(t, "model-trigger").is_some_and(|n| n["text"] == "Fixture Cursor")
    })?;
    w.click("composer")?;
    w.call("key", &["Ctrl+A"])?;
    w.call("type", &["composer", "turn-contract"])?;
    ensure!(node(&w.call("tree", &[])?, "composer").is_some_and(|n| n["text"] == "turn-contract"));
    w.call("key", &["Enter"])?;
    w.wait(|t| {
        t["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["text"] == "校验完成")
    })?;
    Ok(())
}
