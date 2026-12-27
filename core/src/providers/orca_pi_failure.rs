//! Partial port of Orca bab3c9a4 pi/rpc/prompts/rpc-assistant-failure.ts.
//! Copyright (c) 2026 Lovecast Inc., MIT. No credential inspection.
use super::{V, events::Event, text};

#[derive(Default)]
pub(super) struct Failure {
    error: Option<String>,
    aborted: bool,
    retrying: bool,
}

impl Failure {
    pub(super) fn observe(&mut self, raw: &V, event: Event) -> Event {
        let message = &raw["message"];
        match text(&raw["type"]) {
            "message_end" if message["role"] == "assistant" => {
                self.aborted = message["stopReason"] == "aborted";
                self.error = (message["stopReason"] == "error").then(|| {
                    message["errorMessage"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Pi 请求失败")
                        .chars()
                        .take(512)
                        .collect()
                });
            }
            "auto_retry_start" => {
                self.retrying = true;
                self.aborted = false;
            }
            "auto_retry_end" => {
                self.retrying = false;
                self.error = if raw["success"] == true {
                    None
                } else if let Some(reason) = raw["finalError"].as_str().filter(|s| !s.is_empty()) {
                    Some(reason.chars().take(512).collect())
                } else {
                    Some(
                        self.error
                            .take()
                            .unwrap_or_else(|| "Pi 自动重试失败".into()),
                    )
                };
            }
            "compaction_end" | "auto_compaction_end" if raw["willRetry"] == true => {
                self.error = None;
                return Event::RunResumed;
            }
            _ => {}
        }
        if let Event::Settling(error) = event {
            if self.retrying {
                return Event::Ignore;
            }
            if self.aborted {
                return Event::Completed {
                    interrupted: true,
                    error: String::new(),
                };
            }
            return Event::Settling(if error.is_empty() {
                self.error.clone().unwrap_or_default()
            } else {
                error
            });
        }
        event
    }
}
