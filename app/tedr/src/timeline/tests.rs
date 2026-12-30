use super::*;

impl ChatView {
    pub(crate) fn fixture_history_pages(&mut self) {
        use tedr_protocol::timeline::{Batch, Entry};
        let chat = self.chat.as_mut().unwrap();
        let data = &mut chat.data;
        data.feed.hold();
        data.feed.list.scroll_to(ListOffset {
            item_ix: 10,
            offset_in_item: px(6.),
        });
        let key = data.rows[10].key;
        for page in 0..3 {
            data.apply(Batch {
                reset: false,
                own_turn: None,
                prepend: true,
                has_more: Some(page < 2),
                stale: false,
                reason: None,
                entries: (0..4000)
                    .map(|i| Entry {
                        id: format!("past-{page}-{i}"),
                        kind: if i % 2 == 0 { "user" } else { "assistant" }.into(),
                        text: format!("history {page} {i}"),
                        ..Default::default()
                    })
                    .collect(),
            });
            let top = data.feed.list.logical_scroll_top();
            assert_eq!(data.rows[top.item_ix].key, key);
            assert!((top.offset_in_item - px(6.)).abs() <= px(2.));
        }
        chat.sync_reading(&self.rich);
    }
    pub(crate) fn fixture_latest(&mut self) {
        let chat = self.chat.as_mut().unwrap();
        chat.resume_live();
        chat.data.feed.jump();
    }
}
