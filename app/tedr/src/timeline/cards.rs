use super::{actions::icon, model::Row};
use crate::timeline::ChatView;
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_component::{
    Icon, Selectable as _,
    button::{Button, ButtonVariants},
};
use gpui_kit_assets::IconName;
use std::sync::Arc;

fn language(info: &str) -> String {
    let token = info.split_whitespace().next().unwrap_or_default();
    match token.to_lowercase().as_str() {
        "ts" | "typescript" => "TypeScript",
        "tsx" => "TSX",
        "js" | "javascript" => "JavaScript",
        "rs" => "Rust",
        "py" => "Python",
        "sh" => "Shell",
        "json" => "JSON",
        "" => "代码",
        _ => token,
    }
    .to_owned()
}

impl ChatView {
    pub(super) fn block_fill(&self) -> u32 {
        self.p.hover
    }
    fn code_link(
        &self,
        id: String,
        label: String,
        selected: bool,
        cx: &Context<Self>,
        target: Option<chat_list::EntryId>,
        change: impl Fn(&mut super::Chat) + 'static,
    ) -> Div {
        let button = Button::new(SharedString::from(id.clone()))
            .compact()
            .ghost()
            .selected(selected)
            .label(label.clone())
            .on_click(cx.listener(move |d, _, _, cx| {
                if let Some(c) = &mut d.chat {
                    change(c);
                    let list = &c.data.feed.list;
                    if let Some(key) = target {
                        chat_list::sheprd_list::remeasure(
                            list,
                            c.data.rows.iter().map(|r| r.key),
                            key,
                        );
                    } else {
                        let docs = d.rich.docs.borrow();
                        for (i, row) in c.data.rows.iter().enumerate() {
                            if docs
                                .get(&row.body, row.kind.as_ref() == "user")
                                .is_some_and(chat_list::Document::has_code)
                            {
                                chat_list::glide::splice_in_place(list, i..i + 1, 1);
                            }
                        }
                    }
                    cx.notify();
                }
            }));
        self.tagged(button, id, "button", label.into(), selected)
    }
    pub(super) fn code_card(
        &self,
        (entry, key): (chat_list::EntryId, String),
        lang: &str,
        query: Option<SharedString>,
        source: Arc<str>,
        body: &dyn Fn(bool, usize, f32) -> Div,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(c) = &self.chat else {
            return div().into_any_element();
        };
        let searching = query.is_some();
        let open = c.display.code.contains(&key)
            || (!c.nav.collapsed_code.contains(&key)
                && query.is_some_and(|q| {
                    !q.is_empty()
                        && source
                            .lines()
                            .skip(24)
                            .any(|line| line.to_ascii_lowercase().contains(q.as_ref()))
                }));
        let wrap = c.display.wrap;
        let lines = source.lines().count();
        let copy = format!("cc:{key}");
        let button = self.chat_action(
            copy.clone(),
            IconName::Copy,
            "复制代码",
            28.,
            cx,
            move |d, _, cx| d.copy_chat(copy.clone(), source.to_string(), cx),
        );
        let ink = self.chat_ink();
        let toggle = self.code_link(
            format!("cw:{key}"),
            if wrap { "不换行" } else { "换行" }.into(),
            wrap,
            cx,
            None,
            |c| c.display.wrap = !c.display.wrap,
        );
        let header = chat_list::code_block::header(
            &ink,
            12.,
            language(lang),
            [toggle.into_any_element(), button.into_any_element()],
        );
        let size = f32::from(self.font) - 1.;
        let mut block = chat_list::code_block::frame(&ink)
            .w_full()
            .child(header)
            .child(body(wrap, if open { usize::MAX } else { 24 }, size));
        if lines > 24 {
            let label = if open {
                "收起".into()
            } else {
                format!("展开全部 {lines} 行")
            };
            block = block.child(div().px(px(5.)).child(self.code_link(
                format!("cm:{key}"),
                label,
                open,
                cx,
                Some(entry),
                move |c| {
                    if open {
                        c.display.code.remove(&key);
                        if searching {
                            c.nav.collapsed_code.insert(key.clone());
                        }
                    } else {
                        c.nav.collapsed_code.remove(&key);
                        c.display.code.insert(key.clone());
                    }
                },
            )));
        }
        block.into_any_element()
    }
    pub(super) fn plan_header(&self, row: &Row, cx: &Context<Self>) -> Div {
        let text = row.body.clone();
        let export = self.chat_action(
            format!("save-plan:{}", row.id),
            IconName::Download,
            "导出 Markdown",
            26.,
            cx,
            move |_, _, cx| {
                let dir = std::env::home_dir().unwrap_or_default();
                let picker = cx.prompt_for_new_path(&dir, Some("plan.md"));
                let text = text.clone();
                cx.spawn(async move |desk, cx| {
                    let result = match picker.await {
                        Ok(Ok(Some(path))) => {
                            cx.background_executor()
                                .spawn(async move { std::fs::write(path, text.as_bytes()) })
                                .await
                        }
                        Ok(Ok(None)) | Err(_) => return,
                        Ok(Err(_)) => Err(std::io::Error::other("保存窗口不可用")),
                    };
                    if result.is_err() {
                        let _ = desk.update(cx, |d, cx| {
                            d.request(super::view::Action::ExportFailed, cx);
                            cx.notify();
                        });
                    }
                })
                .detach();
            },
        );
        let text = row.body.clone();
        let key = format!("copy-plan:{}", row.id);
        let copy = self.chat_action(
            key.clone(),
            IconName::Copy,
            "复制计划",
            26.,
            cx,
            move |desk, _, cx| desk.copy_chat(key.clone(), text.to_string(), cx),
        );
        let target = row.id.clone();
        let (glyph, label) = if row.expanded {
            (IconName::ChevronsDownUp, "收起计划")
        } else {
            (IconName::ChevronsUpDown, "展开计划")
        };
        let toggle = self.chat_action(
            format!("toggle:{}", row.id),
            glyph,
            label,
            26.,
            cx,
            move |desk, _, cx| desk.toggle_card(&target, false, cx),
        );
        div()
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(13.))
            .text_color(rgb(self.p.muted))
            .child(icon(IconName::Lightbulb, 16.))
            .child(div().flex_1().min_w_0().truncate().child(if row.expanded {
                "计划".into()
            } else {
                row.title.clone()
            }))
            .child(export)
            .child(copy)
            .child(toggle)
    }
    pub(super) fn toggle_card(&mut self, target: &str, summary: bool, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            chat.toggle_detail(target, summary);
            chat.sync_reading(&self.rich);
            cx.notify();
        }
    }
    pub(super) fn disclosure(&self, r: &Row, cx: &Context<Self>) -> Div {
        let p = self.p;
        let summary = matches!(r.kind.as_ref(), "process" | "tools");
        let diff = r.kind.as_ref() == "diff";
        let plan = r.kind.as_ref() == "user";
        let failure = r.kind.as_ref() == "error";
        use tedr_protocol::timeline::ToolClass;
        let (symbol, label) = match ToolClass::of(&r.title) {
            _ if failure => (
                IconName::FileText,
                if r.expanded {
                    "收起详情"
                } else {
                    "查看详情"
                }
                .into(),
            ),
            _ if plan && r.expanded => (IconName::FileText, "收起计划".into()),
            _ if plan => (IconName::FileText, r.title.to_string()),
            _ if summary => (IconName::Terminal, r.title.to_string()),
            _ if r.kind.as_ref() == "compaction" => (IconName::FileText, r.title.to_string()),
            _ if diff => (IconName::Pencil, "修改了文件".into()),
            _ if r.kind.as_ref() == "thinking" => (IconName::Sparkles, r.title.to_string()),
            ToolClass::SubAgent => (IconName::Terminal, "子任务".into()),
            ToolClass::Read => (IconName::FileText, "读取了文件".into()),
            ToolClass::Edit => (IconName::Pencil, "修改了文件".into()),
            ToolClass::Search => (IconName::Search, "搜索了".into()),
            ToolClass::Command => (IconName::Terminal, "命令".into()),
            ToolClass::Fetch => (IconName::Search, "获取网页".into()),
            ToolClass::Tasks => (IconName::FileText, "更新任务".into()),
            ToolClass::Other(_) => (IconName::Wrench, r.title.to_string()),
        };
        let target = r.id.clone();
        let arrow = if r.expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let item = div()
            .id(("disclosure", r.key.0))
            .when(summary, |v| v.w_full())
            .cursor_pointer()
            .flex()
            .items_center()
            .min_h(px(26.))
            .on_click(cx.listener(move |d, _, _, cx| {
                d.toggle_card(&target, summary, cx);
            }));
        let mut head = div()
            .flex()
            .when(!summary, |v| v.w_full())
            .min_w_0()
            .items_center()
            .gap_1()
            .hover(|v| v.text_color(rgb(p.text)))
            .text_size(px(13.))
            .line_height(px(20.))
            .text_color(rgb(p.muted))
            .children((r.kind == "process").then(|| icon(arrow, 13.)))
            .children((r.kind == "tools").then(|| {
                icon(
                    match self.chat.as_ref().map(|c| c.data.tool_class(r)) {
                        Some(ToolClass::Read) => IconName::FileText,
                        Some(ToolClass::Edit) => IconName::Pencil,
                        Some(ToolClass::Search | ToolClass::Fetch) => IconName::Search,
                        _ => IconName::Terminal,
                    },
                    13.,
                )
            }))
            .children((!summary && r.kind.as_ref() != "thinking").then(|| icon(symbol, 13.)))
            .child(
                div()
                    .when(!plan && !summary, |v| v.flex_none())
                    .when(summary, |v| v.min_w_0())
                    .when(plan, |v| v.min_w_0().truncate().text_color(rgb(p.text)))
                    .when(r.failed && !summary, |v| v.text_color(rgb(p.warning)))
                    .child(label.clone()),
            );
        let helper = self
            .chat
            .as_ref()
            .filter(|_| r.kind.as_ref() == "tool")
            .and_then(|chat| chat.data.helper(r));
        let target = helper
            .zip(self.session.as_ref())
            .and_then(|(native, current)| {
                self.children
                    .get_key_value(&format!("{}:codex:{native}", current.machine_id))
            });
        if !summary && !plan && !failure && !matches!(r.kind.as_ref(), "thinking" | "compaction") {
            let preview = match &self.chat {
                _ if helper.is_some() => target.map_or("子任务", |(_, title)| title.as_str()),
                Some(chat) if r.kind.as_ref() == "tool" => chat.data.preview(r),
                _ => r.body.as_ref(),
            };
            let detail = chat_list::rows::file_name(preview).unwrap_or_else(|| {
                if diff {
                    r.title.to_string()
                } else {
                    chat_list::rows::folded_thought(preview)
                }
            });
            if detail != label {
                head = head.child(div().flex_1().min_w_0().truncate().child(detail));
            }
            if diff && let Some((plus, minus)) = chat_list::rows::patch(&r.body).counts {
                head = head
                    .child(div().text_color(rgb(p.online)).child(format!("+{plus}")))
                    .child(
                        div()
                            .text_color(rgb(self.chat_ink().removed))
                            .child(format!("−{minus}")),
                    );
            }
            if helper.is_some()
                && let Some(chat) = &self.chat
            {
                use tedr_protocol::SessionStatus::{Blocked, Error, Unknown, Working};
                let (state, text) = super::task_state(chat.data.task_row_status(r), Unknown);
                let color = match state {
                    Working => p.accent,
                    Blocked | Error => p.warning,
                    _ => p.muted,
                };
                head = head.child(div().flex_none().text_color(rgb(color)).child(
                    if text.is_empty() {
                        "状态未知"
                    } else {
                        text
                    },
                ));
            } else if r.failed {
                head = head.child(div().text_color(rgb(p.warning)).child("失败"));
            }
        }
        if let Some((id, _)) = target {
            let id = id.clone();
            head = head.child(
                Button::new(("open-child", r.key.0))
                    .ghost()
                    .compact()
                    .icon(Icon::default().path("icons/arrow-up-right.svg"))
                    .tooltip("查看子任务")
                    .on_click(cx.listener(move |d, _, _, cx| {
                        cx.stop_propagation();
                        d.request(super::view::Action::Open(id.clone()), cx);
                    })),
            );
        }
        if !summary {
            head = head.child(icon(arrow, 13.));
        }
        self.tagged(
            item.child(head),
            format!(
                "{}:{}",
                if summary { r.kind.as_ref() } else { "toggle" },
                r.id
            ),
            "button",
            label.into(),
            r.expanded,
        )
    }
    pub(super) fn diff_card(&self, row: &Row, copy: Option<Div>, cx: &Context<Self>) -> Div {
        let patch = chat_list::rows::patch(&row.body);
        let p = self.p;
        let mut body = div().min_w_0();
        if row.first || copy.is_some() {
            let file =
                chat_list::rows::file_name(&row.body).unwrap_or_else(|| row.title.to_string());
            let key = format!("path:{}", row.id);
            let bar = div()
                .flex()
                .items_center()
                .h(px(32.))
                .gap(px(6.))
                .px(px(4.))
                .child(icon(IconName::ChevronDown, 12.))
                .child(div().flex_1().min_w_0().truncate().child(file.clone()))
                .when_some(patch.counts, |bar, (plus, minus)| {
                    bar.child(div().text_color(rgb(p.online)).child(format!("+{plus}")))
                        .child(
                            div()
                                .text_color(rgb(self.chat_ink().removed))
                                .child(format!("−{minus}")),
                        )
                })
                .child(self.chat_action(
                    key.clone(),
                    IconName::Copy,
                    "复制完整路径",
                    24.,
                    cx,
                    move |d, _, cx| d.copy_chat(key.clone(), file.clone(), cx),
                ));
            body = body.child(bar.children(copy));
        }
        body.child(
            patch
                .render(self.chat_ink())
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(p.border))
                .overflow_hidden(),
        )
    }
}
