use super::{actions::icon, model::Row};
use crate::Desk;
use gpui::*;
use gpui_kit::assets::IconName;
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

impl Desk {
    pub(super) fn block_fill(&self) -> u32 {
        if self.p.canvas == tedr_theme::DARK.canvas {
            0x1e1f23
        } else {
            0xf7f8fa
        }
    }
    fn code_link(
        &self,
        id: String,
        label: String,
        selected: bool,
        cx: &Context<Self>,
        change: impl Fn(&mut super::Display) + 'static,
    ) -> Div {
        let p = self.p;
        let button = div()
            .id(SharedString::from(id.clone()))
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(rgb(p.muted))
            .hover(move |v| v.text_color(rgb(p.text)).bg(rgb(p.hover)))
            .rounded(px(5.))
            .px(px(7.))
            .child(label.clone())
            .on_click(cx.listener(move |d, _, _, cx| {
                if let Some(c) = &mut d.chat {
                    change(&mut c.display);
                    let list = &c.data.feed.list;
                    let top = list.logical_scroll_top();
                    list.remeasure_items(0..list.item_count());
                    list.scroll_to(top);
                    cx.notify();
                }
            }));
        self.tagged(button, id, "button", label.into(), selected)
    }
    pub(super) fn code_card(
        &self,
        key: String,
        lang: &str,
        source: Arc<str>,
        body: &dyn Fn(bool, usize) -> Stateful<Div>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(c) = &self.chat else {
            return div().into_any_element();
        };
        let open = c.display.code.contains(&key);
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
        let header = div()
            .flex()
            .items_center()
            .h(px(36.))
            .px(px(12.))
            .text_color(rgb(self.p.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .child(language(lang)),
            )
            .child(self.code_link(
                format!("cw:{key}"),
                if wrap { "不换行" } else { "换行" }.into(),
                wrap,
                cx,
                |s| s.wrap = !s.wrap,
            ))
            .child(button);
        let size = f32::from(self.state.font) - 1.;
        let mut block = div()
            .w_full()
            .min_w_0()
            .rounded(px(12.))
            .bg(rgb(self.block_fill()))
            .overflow_hidden()
            .pb(px(10.))
            .child(header)
            .child(
                div().pl(px(16.)).pr(px(10.)).child(
                    body(wrap, if open { usize::MAX } else { 24 })
                        .text_size(px(size))
                        .line_height(px(size * 1.58))
                        .max_h(px(430.))
                        .overflow_y_scroll(),
                ),
            );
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
                move |s| {
                    if !s.code.remove(&key) {
                        s.code.insert(key.clone());
                    }
                },
            )));
        }
        block.into_any_element()
    }
    pub(super) fn disclosure(&self, r: &Row, cx: &Context<Self>) -> Div {
        let p = self.p;
        let summary = r.kind.as_ref() == "process";
        let diff = r.kind.as_ref() == "diff";
        let (symbol, label) = match r.title.as_ref() {
            _ if summary => (IconName::Terminal, r.title.to_string()),
            _ if diff => (IconName::Pencil, "修改了文件".into()),
            "Read" | "read" => (IconName::FileText, "读取了文件".into()),
            "Bash" | "bash" => (IconName::Terminal, "执行了命令".into()),
            "思考过程" => (IconName::Sparkles, r.title.to_string()),
            _ => (IconName::Wrench, r.title.to_string()),
        };
        let target = r.id.clone();
        let mut head = div()
            .id(("disclosure", r.key.0))
            .flex()
            .items_center()
            .h(px(if summary { 30. } else { 28. }))
            .gap(px(6.))
            .px(px(6.))
            .rounded(px(7.))
            .text_size(px(13.))
            .text_color(rgb(p.muted))
            .cursor_pointer()
            .hover(move |v| v.bg(rgb(p.hover)))
            .on_click(cx.listener(move |d, _, _, cx| {
                if let Some(chat) = &mut d.chat {
                    let list = chat.data.feed.list.clone();
                    let top = list.logical_scroll_top();
                    if summary {
                        chat.data.process(&target)
                    } else {
                        chat.data.toggle(&target)
                    }
                    chat.sync_reading(&d.rich);
                    list.scroll_to(top);
                    cx.notify();
                }
            }))
            .child(icon(symbol, 13.))
            .child(div().flex_none().child(label.clone()));
        if !summary {
            let detail = chat_list::rows::file_name(&r.body).unwrap_or_else(|| {
                if diff {
                    r.title.to_string()
                } else {
                    chat_list::rows::folded_thought(&r.body)
                }
            });
            head = head.child(div().flex_1().min_w_0().truncate().child(detail));
            if diff {
                let (plus, minus) = chat_list::rows::counts(&r.body);
                head = head
                    .child(div().text_color(rgb(p.online)).child(format!("+{plus}")))
                    .child(div().text_color(rgb(0xc93a3a)).child(format!("−{minus}")));
            }
            if r.completed {
                head = head.child(icon(IconName::Check, 13.).text_color(rgb(p.online)));
            }
        }
        head = head.child(icon(
            if r.expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            },
            12.,
        ));
        self.tagged(
            head,
            format!("{}:{}", if summary { "process" } else { "toggle" }, r.id),
            "button",
            label.into(),
            r.expanded,
        )
    }
    pub(super) fn diff_card(&self, row: &Row, cx: &Context<Self>) -> Div {
        let p = self.p;
        let mut body = div().min_w_0();
        if row.first {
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
                .child(self.chat_action(
                    key.clone(),
                    IconName::Copy,
                    "复制完整路径",
                    24.,
                    cx,
                    move |d, _, cx| d.copy_chat(key.clone(), file.clone(), cx),
                ));
            body = body.child(bar);
        }
        body.child(
            chat_list::rows::diff(&row.body, self.block_fill(), p.online, 0xc93a3a, p.muted)
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(p.border))
                .overflow_hidden(),
        )
    }
}
