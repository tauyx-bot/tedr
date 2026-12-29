use super::Desk;
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::*;
use serde_json::{Value, json};

pub fn compare_png() -> Result<(), Box<dyn std::error::Error>> {
    let paths: Vec<_> = std::env::args_os().skip(2).collect();
    let [expected, actual, output] = paths.as_slice() else {
        return Err("expected three PNG paths".into());
    };
    let a = image::open(expected)?.into_rgba8();
    let mut b = image::open(actual)?.into_rgba8();
    if a.dimensions() != b.dimensions() {
        return Err("image dimensions differ".into());
    }
    let mut changed = 0u64;
    for (before, after) in a.pixels().zip(b.pixels_mut()) {
        *after = if before == after {
            image::Rgba([255, 255, 255, 255])
        } else {
            changed += 1;
            image::Rgba([215, 30, 65, 255])
        };
    }
    let mut file = std::fs::File::create_new(output)?;
    b.write_to(&mut file, image::ImageFormat::Png)?;
    println!("{changed}");
    Ok(())
}
use std::{
    cell::RefCell,
    io::{self, BufRead, Write},
    rc::Rc,
    sync::mpsc,
    time::Duration,
};

#[derive(Default, Clone)]
pub struct Layout(Rc<RefCell<Vec<Value>>>);
impl Layout {
    pub fn begin(&self) {
        self.0.borrow_mut().clear();
    }
    pub fn probe(
        &self,
        id: String,
        role: &'static str,
        text: String,
        selected: bool,
    ) -> impl IntoElement + use<> {
        let layout = self.clone();
        canvas(
            move |b, w, _| layout.record(&id, role, &text, selected, false, b, w),
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
    pub fn record(
        &self,
        id: &str,
        role: &str,
        text: &str,
        selected: bool,
        focused: bool,
        b: Bounds<Pixels>,
        w: &Window,
    ) {
        let mask = w.content_mask().bounds;
        let clip = b.intersect(&mask);
        // Intersecting fractional bounds can round the recomputed width or height.
        let clipped = b.left() < mask.left()
            || b.top() < mask.top()
            || b.right() > mask.right()
            || b.bottom() > mask.bottom();
        let visible = clip.size.width > px(0.) && clip.size.height > px(0.);
        let mut node = json!({"id":id,"role":role,"text":text,"x":f32::from(b.origin.x),"y":f32::from(b.origin.y),"width":f32::from(b.size.width),"height":f32::from(b.size.height),"visible":visible,"focused":focused,"selected":selected,"clipped":clipped});
        if visible && clipped {
            node["hit"] = json!([
                f32::from(clip.left()),
                f32::from(clip.top()),
                f32::from(clip.size.width),
                f32::from(clip.size.height)
            ]);
        }
        self.0.borrow_mut().push(node);
    }
}
type Reply = Result<Value, &'static str>;
fn rect(nodes: &[Value], id: &str) -> Result<[f32; 4], &'static str> {
    let node = nodes
        .iter()
        .find(|n| n["id"] == id && n["visible"] == true)
        .ok_or("node not visible")?;
    if let Some(hit) = node["hit"].as_array() {
        return Ok(std::array::from_fn(|i| {
            hit[i].as_f64().unwrap_or_default() as f32
        }));
    }
    Ok(["x", "y", "width", "height"].map(|k| node[k].as_f64().unwrap_or_default() as f32))
}
fn number(s: &str) -> Result<f32, &'static str> {
    s.parse::<f32>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or("invalid number")
}
fn position(nodes: &[Value], a: &[String]) -> Result<Point<Pixels>, &'static str> {
    match a {
        [id] if id == "writer-mask:start" || id == "writer-mask:end" => {
            let [x, y, width, height] = rect(nodes, "writer-mask")?;
            Ok(point(
                px(x + if id.ends_with("start") {
                    13.
                } else {
                    width - 13.
                }),
                px(y + height / 2.),
            ))
        }
        [id] if id.starts_with("scrollbar:") => {
            let [x, y, w, h] = rect(nodes, "timeline")?;
            let fraction = number(&id[10..])?;
            if !(0.0..=1.0).contains(&fraction) {
                return Err("invalid scrollbar fraction");
            }
            Ok(point(px(x + w - 6.), px(y + h * fraction)))
        }
        [id] => {
            let [x, y, w, h] = rect(nodes, id)?;
            Ok(point(px(x + w / 2.), px(y + h / 2.)))
        }
        _ => Err("expected node id"),
    }
}

fn execute(
    view: AnyView,
    w: &mut Window,
    cx: &mut App,
    cmd: &str,
    a: &[String],
    frame: u64,
) -> Reply {
    let host = view
        .downcast::<gpui_component::Root>()
        .map_err(|_| "invalid root")?;
    let root = host
        .read(cx)
        .view()
        .clone()
        .downcast::<Desk>()
        .map_err(|_| "invalid desk")?;
    let desk = root.read(cx);
    let nodes = desk
        .layout
        .as_ref()
        .ok_or("automation disabled")?
        .0
        .borrow()
        .clone();
    let size = w.viewport_size();
    let scale = w.scale_factor();
    match cmd {
        #[cfg(windows)]
        "restore-size" => {
            let h = crate::placement::handle(w).ok_or("missing window")?;
            let [width, height] = a else {
                return Err("expected width and height");
            };
            let width = width.parse::<i32>().map_err(|_| "width")?;
            let height = height.parse::<i32>().map_err(|_| "height")?;
            if !matches!(
                (width, height),
                (1050, 690) | (1800, 1170) | (1920, 1182) | (2560, 1334)
            ) {
                return Err("unexpected resolution");
            }
            use windows_sys::Win32::{
                Foundation::RECT,
                UI::WindowsAndMessaging::{GetClientRect, GetWindowRect},
            };
            let (mut outer, mut client) = (RECT::default(), RECT::default());
            if unsafe { GetWindowRect(h, &mut outer) } == 0
                || unsafe { GetClientRect(h, &mut client) } == 0
            {
                return Err("missing bounds");
            }
            let width = width + outer.right - outer.left - client.right;
            let height = height + outer.bottom - outer.top - client.bottom;
            if !crate::placement::schedule(h, [0, 0, width, height, 0]) {
                return Err("could not schedule placement");
            }
            return Ok(json!({}));
        }
        "label-selection" => {
            return Ok(json!({"text":gpui_base::TextSelection::selected_text(w,cx)}));
        }
        "clipboard" => {
            return Ok(json!({"text": cx.global::<multiline_input::IsolatedClipboard>().0}));
        }
        "copy-selection" => {
            cx.global_mut::<multiline_input::IsolatedClipboard>().0 = None;
            let key = Keystroke::parse_with_os("ctrl-c", cx.platform_info().os)
                .map_err(|_| "invalid copy key")?;
            w.dispatch_keystroke(key, cx);
            return Ok(json!({"text": cx.global::<multiline_input::IsolatedClipboard>().0}));
        }
        "reading" => return Ok(desk.reading_metrics()),
        "tree" => {
            return Ok(
                json!({"width":f32::from(size.width),"height":f32::from(size.height),"scale":scale,"frame":frame,"theme":"light","link":format!("{:?}",desk.state.link).to_lowercase(),"status":desk.state.current.as_ref().map(|s|&s.status),"nodes":nodes,"timelineRows":desk.timeline_rows(),"selection":desk.selected_text()}),
            );
        }
        "metrics" => {
            return Ok(
                json!({"frame":frame,"nodes":nodes.len(),"machines":desk.state.data.machines.len(),"sessions":desk.state.sessions.len(),"drafts":desk.drafts.len(),"lastBatch":desk.last_batch()}),
            );
        }
        "screenshot" | "highlight-pixels" => {
            let mut img = w.render_to_image().map_err(|_| "render_to_image failed")?;
            if let Some(id) = a.first() {
                let [x, y, width, height] = rect(&nodes, id)?;
                let x0 = (x * scale).floor() as u32;
                let y0 = (y * scale).floor() as u32;
                let x1 = img.width().min(((x + width) * scale).ceil() as u32);
                let y1 = img.height().min(((y + height) * scale).ceil() as u32);
                if x1 <= x0 || y1 <= y0 {
                    return Err("empty crop");
                }
                img = image::imageops::crop_imm(&img, x0, y0, x1 - x0, y1 - y0).to_image();
            }
            if cmd == "highlight-pixels" {
                return Ok(
                    json!({"count": img.pixels().filter(|p| p.0[..3] == [255, 223, 131]).count()}),
                );
            }
            let mut png = io::Cursor::new(Vec::new());
            img.write_to(&mut png, image::ImageFormat::Png)
                .map_err(|_| "png encoding failed")?;
            return Ok(json!({"png":STANDARD.encode(png.into_inner())}));
        }
        "compose" => {
            let [text] = a else {
                return Err("expected composition");
            };
            rect(&nodes, "composer")?;
            let field = desk.input.clone().ok_or("no composer")?;
            w.focus(&field.read(cx).focus.clone(), cx);
            field.update(cx, |input, cx| {
                input.replace_and_mark_text_in_range(None, text, None, w, cx)
            });
        }
        "type" | "key" | "ime-key" => {
            let text = match a {
                [text] => text,
                [id, text]
                    if matches!(
                        id.as_str(),
                        "composer"
                            | "run-command"
                            | "run-cwd"
                            | "nav-input"
                            | "model-input"
                            | "question-text"
                            | "find-input"
                    ) =>
                {
                    text
                }
                _ => return Err("expected text or key"),
            };
            if matches!(a,[id,_] if id=="find-input") {
                let field = desk.find_input().ok_or("find closed")?;
                field.update(cx, |input, cx| input.set_value(text.to_owned(), w, cx));
            } else if matches!(a,[id,_] if id=="nav-input") {
                let field = desk
                    .nav
                    .edit
                    .as_ref()
                    .ok_or("no navigation input")?
                    .1
                    .clone();
                field.update(cx, |input, cx| {
                    input.focus(w, cx);
                    input.set_value(text.to_owned(), w, cx);
                });
            } else if matches!(a,[id,_] if id=="model-input") {
                let field = desk.composer_model_input().ok_or("model menu closed")?;
                field.update(cx, |input, cx| {
                    input.focus(w, cx);
                    input.set_value(text.to_owned(), w, cx);
                });
            } else if cmd == "type" {
                let field = match a {
                    [id, _] if id == "question-text" => {
                        rect(&nodes, id)?;
                        desk.question_input().ok_or("no question input")?
                    }
                    [id, _] if id == "run-command" || id == "run-cwd" => {
                        let form = desk.controls.form.as_ref().ok_or("no run form")?;
                        rect(&nodes, id)?;
                        if id == "run-command" {
                            form.command.clone()
                        } else {
                            form.cwd.clone()
                        }
                    }
                    _ => desk.input.clone().ok_or("no composer")?,
                };
                w.focus(&field.read(cx).focus.clone(), cx);
                if cmd == "type" {
                    field.update(cx, |input, cx| {
                        input.replace_text_in_range(None, text, w, cx)
                    });
                }
            }
            if matches!(cmd, "key" | "ime-key") {
                let key = Keystroke::parse_with_os(
                    &text.to_lowercase().replace('+', "-"),
                    cx.platform_info().os,
                )
                .map_err(|_| "invalid key")?;
                if cmd == "ime-key" {
                    // The IME delivers the candidate separately, without GPUI's simulated character.
                    w.dispatch_event(
                        PlatformInput::KeyDown(KeyDownEvent {
                            keystroke: key,
                            is_held: false,
                            prefer_character_input: true,
                        }),
                        cx,
                    );
                } else {
                    w.dispatch_keystroke(key, cx);
                }
            }
        }
        "click" | "right-click" | "double-click" | "hover" | "drag" | "scroll" | "scroll-lines" => {
            let button = if cmd == "right-click" {
                MouseButton::Right
            } else {
                MouseButton::Left
            };
            let modifiers = Modifiers::default();
            let (from, to) = match (cmd, a.len()) {
                ("drag", 2) | ("scroll" | "scroll-lines", 2 | 3) => a.split_at(1),
                ("scroll" | "scroll-lines" | "drag", _) => return Err("invalid gesture"),
                _ => (a, &[][..]),
            };
            let position0 = position(&nodes, from)?;
            let end = if cmd == "drag" {
                position(&nodes, to)?
            } else {
                position0
            };
            let motion = |position, pressed_button| {
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button,
                    modifiers,
                })
            };
            w.dispatch_event(motion(position0, None), cx);
            if matches!(cmd, "scroll" | "scroll-lines") {
                let (dx, dy) = match to {
                    [y] => (0., number(y)?),
                    [x, y] => (number(x)?, number(y)?),
                    _ => return Err("expected scroll delta"),
                };
                w.dispatch_event(
                    ScrollEvent {
                        position: position0,
                        modifiers,
                        delta: if cmd == "scroll-lines" {
                            ScrollDelta::Lines(point(dx, dy))
                        } else {
                            ScrollDelta::Pixels(point(px(dx), px(dy)))
                        },
                        touch_phase: TouchPhase::Moved,
                        source: ScrollSource::Pointer,
                    }
                    .to_platform_input(),
                    cx,
                );
            } else if cmd != "hover" {
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position: position0,
                        button,
                        modifiers,
                        click_count: if cmd == "double-click" { 2 } else { 1 },
                        first_mouse: false,
                    }),
                    cx,
                );
                if cmd == "drag" {
                    if from
                        .first()
                        .is_some_and(|id| id.starts_with("effort:") || id.starts_with("scrollbar:"))
                    {
                        w.dispatch_event(
                            motion(position0 + (end - position0) * 0.5, Some(button)),
                            cx,
                        );
                    }
                    w.dispatch_event(motion(end, Some(button)), cx);
                }
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position: end,
                        button,
                        modifiers,
                        click_count: if cmd == "double-click" { 2 } else { 1 },
                    }),
                    cx,
                );
            }
        }
        _ => return Err("unknown command"),
    }
    w.refresh();
    Ok(json!({}))
}

pub async fn run(handle: AnyWindowHandle, cx: &mut AsyncApp) {
    let (tx, rx) = mpsc::sync_channel(1);
    let (out, replies) = mpsc::sync_channel::<Value>(1);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
            let Ok(reply) = replies.recv() else { break };
            let mut stdout = io::stdout().lock();
            if writeln!(stdout, "{reply}")
                .and_then(|_| stdout.flush())
                .is_err()
            {
                break;
            }
        }
    });
    // Original desktop captures: 1920x1230 at 150%, including 48px of Windows chrome.
    let target = if std::env::var_os("TEDR_TEST_DEFAULT_WINDOW").is_some() {
        size(px(1200.), px(780.))
    } else {
        size(px(1280.), px(788.))
    };
    let mut requested = target;
    for attempt in 0..4 {
        if handle
            .update(cx, |_, w, _| {
                if w.viewport_size() == target {
                    return true;
                }
                if attempt > 0 {
                    let actual = w.viewport_size();
                    requested.width += target.width - actual.width;
                    requested.height += target.height - actual.height;
                }
                w.resize(requested);
                false
            })
            .unwrap_or(true)
        {
            break;
        }
        cx.background_executor()
            .timer(Duration::from_millis(60))
            .await;
    }
    let mut frame = 0u64;
    loop {
        let line = match rx.try_recv() {
            Ok(line) => line,
            Err(mpsc::TryRecvError::Disconnected) => break,
            Err(mpsc::TryRecvError::Empty) => {
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
                continue;
            }
        };
        let request = serde_json::from_str::<Value>(&line).unwrap_or(Value::Null);
        let cmd = request["cmd"].as_str().unwrap_or_default();
        let args = serde_json::from_value::<Vec<String>>(request["args"].clone());
        let mut started = std::time::Instant::now();
        let mut result = match args {
            Ok(args) => handle
                .update(cx, |v, w, cx| {
                    if cmd == "reading" {
                        return execute(v, w, cx, cmd, &args, frame);
                    }
                    let draw = std::time::Instant::now();
                    w.refresh();
                    w.draw(cx).clear(cx);
                    let draw_ms = draw.elapsed().as_secs_f64() * 1000.;
                    frame += 1;
                    started = std::time::Instant::now();
                    let mut result = execute(v, w, cx, cmd, &args, frame)?;
                    if cmd == "metrics" {
                        result["drawMs"] = json!(draw_ms);
                    }
                    Ok(result)
                })
                .unwrap_or(Err("window closed")),
            Err(_) => Err("expected string args"),
        };
        if result.is_ok() && !matches!(cmd, "tree" | "metrics" | "screenshot" | "reading") {
            if handle
                .update(cx, |_, w, cx| {
                    w.refresh();
                    w.draw(cx).clear(cx);
                    frame += 1;
                    if let Ok(value) = &mut result {
                        value["drawMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
                    }
                })
                .is_err()
            {
                break;
            }
        }
        let reply = match result {
            Ok(data) => json!({"ok":true,"data":data}),
            Err(error) => json!({"ok":false,"error":error}),
        };
        if out.try_send(reply).is_err() {
            break;
        }
    }
    cx.update(|cx| cx.quit());
}
