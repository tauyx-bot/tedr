use super::*;
use crate::providers::events::Event;
impl Live {
    pub(super) fn activity(&self, core: &Core) {
        if self.turn.is_empty() {
            return;
        }
        let label = if self.stream.compacting {
            Some("正在压缩上下文…")
        } else if self.stream.retrying {
            Some("正在自动重试…")
        } else {
            None
        };
        self.timeline(
            core,
            vec![json!({
                "id":format!("{}:activity",self.turn),"kind":"notice",
                "turn":{"id":self.stream.turn_id},"text":label.unwrap_or_default(),
                "status":if label.is_some(){"running"}else{"removed"}
            })],
            None,
        );
    }
    pub(super) async fn answer(
        &mut self,
        core: &Core,
        answer: Option<(&str, &std::collections::BTreeMap<String, Vec<String>>)>,
        selected: Option<&str>,
    ) -> Result<()> {
        ensure!(!self.stopped, "请求已结束");
        let ask = self.ask.as_ref().ok_or_else(|| anyhow!("请求已结束"))?;
        let agent = self.agent.as_mut().ok_or_else(|| anyhow!("连接不可用"))?;
        ask.respond(agent, answer, selected).await?;
        self.row.view.settings.clone_from(&agent.settings);
        self.advance_prompt(core).await
    }
    async fn advance_prompt(&mut self, core: &Core) -> Result<()> {
        self.clear_ask();
        if let Some(next) = self.waiting.pop_front() {
            return self.present(core, next).await;
        }
        self.row.view.status = SessionStatus::Working;
        self.publish(core);
        self.check_idle()
    }
    async fn present(&mut self, core: &Core, mut ask: Interaction) -> Result<()> {
        // A state reply requested before the interaction cannot settle this turn.
        if self.stream.settling.is_some() {
            self.stream.revision += 1;
        }
        if let Some(a) = ask.approval.as_mut()
            && a.cwd.is_empty()
        {
            a.cwd = self.row.view.cwd.clone();
        }
        self.row.view.questionnaire = ask.questionnaire.clone();
        self.row.view.approval = ask.approval.clone();
        self.row.view.actions = ask.actions.clone();
        let entry = json!({"id":format!("ask:{}",ask.token),"kind":ask.kind,"text":if ask.title.is_empty(){"需要确认"}else{&ask.title}});
        self.ask = Some(ask);
        self.row.view.status = SessionStatus::Blocked;
        self.publish(core);
        self.record(core, entry, None).await
    }
    /// Tells the Agent that nobody will answer, so it does not wait forever.
    async fn refuse(&mut self, core: &Core, v: &V, why: &str) -> Result<()> {
        let agent = self.agent.as_ref().ok_or(AgentError::Disconnected)?;
        let text = Interaction::refuse(agent, v, why).await?;
        self.record(
            core,
            json!({"id":Uuid::new_v4().to_string(),"kind":"error","text":text}),
            None,
        )
        .await
    }
    pub(super) fn clear_ask(&mut self) {
        self.ask = None;
        self.row.view.actions.clear();
        self.row.view.questionnaire = None;
        self.row.view.approval = None;
    }
    pub(super) async fn finish(&mut self, core: &Arc<Core>, error: &str) -> Result<()> {
        if self.turn.is_empty() {
            return Ok(());
        }
        let wake = self.stream.wake.take();
        if let Some(window) = self.stream.cursor_window.take()
            && self.stream.receipts.front() == Some(&self.turn)
            && let Some(text) = self
                .stream
                .opener
                .as_ref()
                .and_then(|row| row["text"].as_str())
            && let Some(receipt) = window.receipt(text.to_owned()).await
        {
            self.confirm_receipt(core, &self.turn, None, receipt)
                .await?;
        }
        self.settle(core).await?;
        if let Some((parent, Some(receipt))) = wake
            && error.is_empty()
            && !self.stopped
        {
            self.confirm_receipt(core, &self.turn, Some(&parent), receipt)
                .await?;
        }
        use tedr_protocol::timeline::TurnStatus;
        self.close_turn(
            core,
            if !error.is_empty() {
                TurnStatus::Failed
            } else if self.stopped {
                TurnStatus::Interrupted
            } else {
                TurnStatus::Completed
            },
        )
        .await?;
        self.waiting.clear();
        self.clear_ask();
        self.last = Instant::now();
        self.row.view.status = if error.is_empty() {
            SessionStatus::Idle
        } else {
            SessionStatus::Error
        };
        if !error.is_empty() {
            self.stopped = true;
            self.record(
                core,
                json!({"id":Uuid::new_v4().to_string(),"kind":"error","text":error}),
                None,
            )
            .await?;
        }
        self.turn.clear();
        self.publish(core);
        self.save(core).await?;
        self.next(core).await
    }
    fn check_idle(&mut self) -> Result<()> {
        if self.turn.is_empty() || self.stream.settling.is_none() || self.ask.is_some() {
            return Ok(());
        }
        let pipe = self
            .agent
            .as_ref()
            .ok_or(AgentError::Disconnected)?
            .pipe
            .clone();
        self.stream.revision += 1;
        let revision = self.stream.revision;
        tokio::spawn(async move {
            let idle = Agent::pi_idle(&pipe).await;
            // A control response must not overtake notifications already read from stdout.
            if let Some(tx) = pipe.notifications.upgrade() {
                let _ = tx
                    .send(crate::process::Incoming::Idle(revision, idle))
                    .await;
            }
        });
        Ok(())
    }
    pub(super) async fn event(&mut self, core: &Arc<Core>, v: V) -> Result<()> {
        let Some(agent) = self.agent.as_mut() else {
            return Ok(());
        };
        let event = Event::decode(agent, &v, |call| {
            self.stream.tools.get(&tedr_protocol::timeline::tool_row_id(
                &self.stream.turn_id,
                call,
            ))
        });
        if let Event::Batch(batch) = event {
            for event in batch {
                self.apply_event(core, &v, event).await?;
            }
            return Ok(());
        }
        self.apply_event(core, &v, event).await
    }
    async fn apply_event(&mut self, core: &Arc<Core>, v: &V, event: Event) -> Result<()> {
        if self.stream.retrying
            && matches!(
                event,
                Event::Delta { .. } | Event::TextItem { .. } | Event::ReplaceDraft { .. }
            )
        {
            self.stream.retrying = false;
            self.activity(core);
        }
        if self.stream.settling.is_some()
            && matches!(
                event,
                Event::RunResumed { .. }
                    | Event::Retry(true)
                    | Event::MessageStart(_)
                    | Event::BlockDelta { .. }
                    | Event::BlockEnd { .. }
                    | Event::MessageEnd(_)
                    | Event::Tool(_)
            )
        {
            self.stream.settling = None;
            self.stream.revision += 1;
        }
        if !matches!(
            event,
            Event::Delta { .. } | Event::BlockDelta { .. } | Event::Ignore
        ) {
            self.flush(core);
        }
        match event {
            Event::IdentityMismatch => return Err(AgentError::Identity.into()),
            Event::Batch(_) => bail!("嵌套消息批次无效"),
            Event::Receipt(receipt) => {
                self.stream.open = None;
                if let Some((_, wake)) = &mut self.stream.wake {
                    if wake.is_none() {
                        *wake = Some(receipt);
                    }
                } else if let Some(submission) = self.stream.receipts.pop_front() {
                    self.confirm_receipt(core, &submission, None, receipt)
                        .await?;
                }
            }
            Event::Media(mut row) => {
                if !self.turn.is_empty() {
                    row.id = format!("{}:media:{}", self.turn, row.id);
                    row.turn.id.clone_from(&self.stream.turn_id);
                    self.stream.open = None;
                    self.record(core, json!(row), None).await?;
                }
            }
            Event::ReplaceDraft {
                old,
                item,
                body,
                closed,
                phase,
            } => {
                self.replace_draft(core, &old, item, body, closed, phase)
                    .await?;
            }
            Event::TextItem {
                kind,
                item,
                body,
                phase,
            } => self.complete_text(core, kind, item, body, phase).await?,
            Event::Boundary => self.stream.open = None,
            Event::Settling(error) => {
                self.stream.settling = Some(error);
                self.check_idle()?;
            }
            Event::Notice(body) => {
                if !body.trim().is_empty() {
                    self.stream.messages.custom_ordinal += 1;
                    let id = if self.turn.is_empty() {
                        uuid::Uuid::new_v4().to_string()
                    } else {
                        format!(
                            "{}:custom:{}",
                            self.turn, self.stream.messages.custom_ordinal
                        )
                    };
                    self.record(core, json!({"id":id,"kind":"notice","text":body}), None)
                        .await?;
                }
            }
            Event::RunResumed { starts_run } => {
                self.stream.open = None;
                // Pi extensions can open a run without a local submission (Orca rpc-turns.ts).
                if starts_run && self.turn.is_empty() && self.ask.is_none() {
                    self.stream.wake = Some((self.stream.turn_id.clone(), None));
                    self.turn = format!("run:{}", Uuid::new_v4());
                    self.stream.turn_id.clone_from(&self.turn);
                    self.stream.started = Instant::now();
                    self.stream.revision += 1;
                    self.stopped = false;
                    self.row.view.status = SessionStatus::Working;
                    self.publish(core);
                }
            }
            Event::Retry(start) => {
                self.stream.open = None;
                self.stream.retrying = start && !self.turn.is_empty();
                self.activity(core);
            }
            Event::CompactionStart => {
                self.stream.revision += 1;
                self.stream.open = None;
                self.stream.compacting = !self.turn.is_empty();
                self.activity(core);
            }
            Event::CompactionDone { row, retry } => {
                self.stream.compacting = false;
                self.activity(core);
                if let Some(mut row) = row
                    && !self.turn.is_empty()
                {
                    if row.id.is_empty() {
                        row.id = format!("{}:compaction:{}", self.turn, Uuid::new_v4());
                    }
                    row.turn.id.clone_from(&self.stream.turn_id);
                    self.record(core, json!(row), None).await?;
                }
                if retry && let Some(error) = &mut self.stream.settling {
                    error.clear();
                }
                self.check_idle()?;
            }
            Event::MessageStart(timestamp) => {
                self.stream.open = None;
                self.stream.messages.start(timestamp, self.generation);
            }
            Event::BlockEnd { index, kind, body } => {
                let item = self.stream.messages.key(self.generation, index, kind);
                self.complete_text(core, kind, item, body, Default::default())
                    .await?;
            }
            Event::BlockDelta { index, kind, text } => {
                if !self.turn.is_empty() && !text.is_empty() {
                    let item = self.stream.messages.key(self.generation, index, kind);
                    self.delta(core, kind, item, &text).await?;
                }
            }
            Event::TextSnapshots(blocks) => {
                for (item, kind, body) in blocks {
                    self.complete_text(core, kind, item, body, Default::default())
                        .await?;
                }
            }
            Event::MessageEnd(blocks) => {
                for (index, kind, body) in blocks {
                    let item = self.stream.messages.key(self.generation, index, kind);
                    if kind == "image" && !self.turn.is_empty() {
                        let row = json!({"id":format!("{}:media:{item}",self.turn),"kind":kind,"image":body,
                            "text":"","blocks":[tedr_protocol::timeline::ContentBlock::OutputImage],
                            "turn":{"id":self.stream.turn_id,"itemId":item}});
                        self.record(core, row, None).await?;
                    } else {
                        self.complete_text(core, kind, item, body, Default::default())
                            .await?;
                    }
                }
                self.stream.messages.end();
                self.stream.open = None;
            }
            Event::Ignore => {}
            Event::Withdraw(id) => {
                self.waiting.retain(|ask| !ask.matches_request(&id));
                if self
                    .ask
                    .as_ref()
                    .is_some_and(|ask| ask.matches_request(&id))
                {
                    self.advance_prompt(core).await?;
                }
            }
            Event::Interaction(request) => match request {
                Ok(None) => {}
                Ok(Some(ask)) if self.stopped => {
                    ask.cancel(self.agent.as_ref().ok_or(AgentError::Disconnected)?)
                        .await?;
                }
                Ok(Some(ask)) if self.ask.is_none() => self.present(core, ask).await?,
                Ok(Some(ask)) if self.waiting.len() < 32 => self.waiting.push_back(ask),
                Ok(Some(_)) => self.refuse(core, v, "等待回答的请求过多").await?,
                Err(e) => self.refuse(core, v, &e.to_string()).await?,
            },
            Event::Completed { interrupted, error } => {
                if self.turn.is_empty() {
                    return Ok(());
                }
                if interrupted {
                    self.stopped = true;
                }
                self.finish(core, &error).await?;
            }
            Event::Usage(usage) => {
                if let Some(agent) = self.agent.as_mut() {
                    agent.settings.usage = Some(usage.clone());
                }
                self.row.view.settings.usage = Some(usage);
                self.publish(core);
            }
            Event::Config(config) => {
                let a = self.agent.as_mut().ok_or_else(|| anyhow!("连接不可用"))?;
                a.apply_config(&config);
                self.row.view.settings = a.settings.clone();
                self.publish(core);
                self.save(core).await?;
            }
            Event::Ack(reply) => {
                self.agent
                    .as_ref()
                    .ok_or_else(|| anyhow!("连接不可用"))?
                    .pipe
                    .write(reply)
                    .await?
            }
            Event::Tool(rows) => {
                self.stream.messages.end();
                self.tools(core, rows).await?;
            }
            Event::Delta {
                kind,
                item,
                text: delta,
            } => {
                if !delta.is_empty() && !self.turn.is_empty() {
                    self.delta(core, kind, item, &delta).await?;
                }
            }
        }
        Ok(())
    }
}
