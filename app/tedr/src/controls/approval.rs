use super::*;
impl Desk {
    pub(super) fn approval_panel(
        &self,
        request: &tedr_protocol::Approval,
        limit: f32,
        bar: Div,
    ) -> Div {
        let p = self.p;
        let title = match request.kind.as_str() {
            "item/commandExecution/requestApproval" => "确认执行命令",
            "item/fileChange/requestApproval" => "确认文件修改",
            "item/permissions/requestApproval" => "确认权限请求",
            "cursor/create_plan" => "确认计划",
            _ => "需要确认",
        };
        let mut body = div()
            .id("approval-content")
            .flex()
            .flex_col()
            .gap_2()
            .max_h(px((limit - 112.).max(60.)))
            .overflow_y_scroll();
        if !request.reason.is_empty() {
            body = body.child(request.reason.clone());
        }
        if !request.command.is_empty() {
            body = body.child(
                div()
                    .bg(rgb(p.sidebar))
                    .rounded_md()
                    .p_2()
                    .font_family("Consolas")
                    .child(request.command.clone()),
            );
        }
        for (i, change) in request.changes.iter().enumerate() {
            body = body.child(
                self.tracked(
                    div(),
                    &format!("approval-path:{i}"),
                    "text",
                    &change.path,
                    false,
                )
                .font_weight(FontWeight::MEDIUM)
                .child(change.path.clone()),
            );
            if !change.diff.is_empty() {
                body = body.child(
                    chat_list::rows::patch(&change.diff)
                        .render(chat_list::Ink {
                            surface: p.sidebar,
                            ..crate::rich::ink(p)
                        })
                        .rounded_md(),
                );
            }
        }
        if !request.cwd.is_empty() {
            body = body.child(
                div()
                    .text_size(px(13.))
                    .text_color(rgb(p.muted))
                    .child(request.cwd.clone()),
            );
        }
        let panel = self
            .tracked(div(), "approval-panel", "group", title, false)
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .pt_3()
            .rounded(px(tedr_theme::PANEL_RADIUS))
            .border_1()
            .border_color(rgb(p.border))
            .bg(rgb(p.canvas))
            .shadow_md()
            .child(div().font_weight(FontWeight::MEDIUM).child(title))
            .child(body)
            .child(bar);
        panel
    }
}
