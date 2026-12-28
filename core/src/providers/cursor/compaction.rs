//! ACP v1 compaction upserts and summary chunks share a single timeline position.
use super::{Entry, Event, acp};

pub(super) fn apply(change: acp::SessionUpdate, previous: Option<&Entry>) -> Event {
    use acp::{CompactionStatus as Status, SessionUpdate::*};
    let (id, status, summary, error, append) = match change {
        CompactionUpdate(p) => {
            let status = match p.status {
                Status::Completed => "completed",
                Status::Failed => "failed",
                Status::Cancelled => "interrupted",
                _ => "running",
            };
            let summary = (!p.summary.is_undefined()).then(|| p.summary.take().unwrap_or_default());
            let error = (!p.error.is_undefined()).then(|| p.error.take());
            (p.compaction_id, status, summary, error, false)
        }
        CompactionSummaryChunk(p) => (
            p.compaction_id,
            "running",
            Some(vec![p.content]),
            None,
            true,
        ),
        _ => return Event::Ignore,
    };
    if id.0.trim().is_empty()
        || previous.is_some_and(|row| {
            row.kind != "compaction"
                || (status == "running" && Entry::terminal_status(row.status.as_deref()))
        })
    {
        return Event::Ignore;
    }
    let mut row = Entry {
        id: format!("compaction:{}", id.0),
        kind: "compaction".into(),
        status: Some(status.into()),
        name: error.unwrap_or_else(|| previous.and_then(|r| r.name.clone())),
        ..Default::default()
    };
    row.turn.item_id = Some(id.0.to_string());
    if (append || summary.is_none())
        && let Some(prior) = previous
    {
        row.text.clone_from(&prior.text);
        row.blocks.clone_from(&prior.blocks);
    }
    for block in summary.into_iter().flatten() {
        match block {
            acp::ContentBlock::Text(t) => row.text.push_str(&t.text),
            acp::ContentBlock::Resource(acp::EmbeddedResource {
                resource: acp::EmbeddedResourceResource::TextResourceContents(t),
                ..
            }) => row.text.push_str(&t.text),
            other => {
                if let Some(resource) = super::media_entry(other) {
                    if let Some(data) = resource.image {
                        row.blocks
                            .push(tedr_protocol::timeline::ContentBlock::InlineImage { data });
                    } else {
                        row.blocks.extend(resource.blocks);
                    }
                }
            }
        }
    }
    Event::Tool(vec![row])
}
