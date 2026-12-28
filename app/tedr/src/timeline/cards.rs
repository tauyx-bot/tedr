use super::{actions::icon, model::Row};
use crate::Desk;
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_component::{
    Selectable as _,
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

impl Desk {
    pub(super) fn block_fill(&self) -> u32 {
        self.p.hover
    }
    fn code_link(
        &self,
        id: String,
        label: String,
        selected: bool,
        cx: &Context<Self>,
        change: impl Fn(&mut super::Display) + 'static,
    ) -> Div {
        let button = Button::new(SharedString::from(id.clone()))
            .compact()
            .ghost()
            .selected(selected)
            .label(label.clone())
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
        body: &dyn Fn(bool, usize, f32) -> Div,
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
        let ink = chat_list::Ink {
            text: self.p.text,
            muted: self.p.muted,
            accent: self.p.accent,
            border: self.p.border,
            surface: self.block_fill(),
        };
        let toggle = self.code_link(
            format!("cw:{key}"),
            if wrap { "不换行" } else { "换行" }.into(),
            wrap,
            cx,
            |s| s.wrap = !s.wrap,
        );
        let header = chat_list::code_block::header(
            &ink,
            12.,
            language(lang),
            [toggle.into_any_element(), button.into_any_element()],
        );
        let size = f32::from(self.state.font) - 1.;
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
        let summary = matches!(r.kind.as_ref(), "process" | "tools");
        let diff = r.kind.as_ref() == "diff";
        let plan = matches!(r.kind.as_ref(), "user" | "plan");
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
        let item = div()
            .id(("disclosure", r.key.0))
            .cursor_pointer()
            .flex()
            .items_center()
            .min_h(px(26.))
            .on_click(cx.listener(move |d, _, _, cx| {
                if let Some(chat) = &mut d.chat {
                    let list = chat.data.feed.list.clone();
                    let top = list.logical_scroll_top();
                    chat.data.feed.hold();
                    chat.toggle_detail(&target, summary);
                    chat.sync_reading(&d.rich);
                    list.scroll_to(top);
                    cx.notify();
                }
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
            .children(
                (r.kind.as_ref() != "process" && r.kind.as_ref() != "thinking")
                    .then(|| icon(symbol, 13.)),
            )
            .child(
                div()
                    .when(!plan, |v| v.flex_none())
                    .when(plan, |v| v.min_w_0().truncate().text_color(rgb(p.text)))
                    .when(r.failed && !summary, |v| v.text_color(rgb(0xba3434)))
                    .child(label.clone()),
            );
        if !summary && !plan && !failure && !matches!(r.kind.as_ref(), "thinking" | "compaction") {
            let preview = match &self.chat {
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
            head = head.child(div().flex_1().min_w_0().truncate().child(detail));
            if diff {
                let (plus, minus) = chat_list::rows::counts(&r.body);
                head = head
                    .child(div().text_color(rgb(p.online)).child(format!("+{plus}")))
                    .child(div().text_color(rgb(0xc93a3a)).child(format!("−{minus}")));
            }
            if r.failed {
                head = head.child(div().text_color(rgb(0xba3434)).child("失败"));
            }
        }
        head = head.child(icon(
            if r.expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            },
            13.,
        ));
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
        let p = self.p;
        let mut body = div().min_w_0();
        if row.first || copy.is_some() {
            let (plus, minus) = chat_list::rows::counts(&row.body);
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
                .child(div().text_color(rgb(p.online)).child(format!("+{plus}")))
                .child(div().text_color(rgb(0xc93a3a)).child(format!("−{minus}")))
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
            chat_list::rows::diff(&row.body, self.block_fill(), p.online, 0xc93a3a, p.muted)
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(p.border))
                .overflow_hidden(),
        )
    }
}
