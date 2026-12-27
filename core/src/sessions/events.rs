use super::*;
use crate::providers::events::Event;
impl Live {
    pub(super) async fn answer(
        &mut self,
        core: &Core,
        answer: Option<(&str, &std::collections::BTreeMap<String, Vec<String>>)>,
        selected: Option<&str>,
    ) -> Result<()> {
        let ask = self.ask.as_ref().ok_or_else(|| anyhow!("请求已结束"))?;
        let agent = self.agent.as_ref().ok_or_else(|| anyhow!("连接不可用"))?;
        ask.respond(agent, answer, selected).await?;
        self.clear_ask();
        self.row.view.status = SessionStatus::Working;
        self.publish(core);
        Ok(())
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
        if self.cli.take().is_some() {
            self.generation += 1;
        }
        let pending = self.partial.drain(..).map(|v| json!(v)).collect::<Vec<_>>();
        if !pending.is_empty() {
            core.db.upsert(self.id(), pending).await?;
        }
        self.turn.clear();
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
        self.publish(core);
        self.save(core).await?;
        self.next(core).await
    }
    pub(super) async fn event(&mut self, core: &Arc<Core>, v: V) -> Result<()> {
        let provider = self.kind().parse().map_err(|_| anyhow!("未知 Agent"))?;
        let native_turn = self
            .agent
            .as_ref()
            .map_or(self.turn.as_str(), |a| a.turn.as_str());
        match Event::decode(
            provider,
            self.row.cli == Some(true),
            &v,
            &self.row.native,
            native_turn,
            &mut self.streamed,
        ) {
            Event::Ignore => {}
            Event::Interaction(request) => {
                let Some(mut ask) = request? else {
                    return Ok(());
                };
                ensure!(self.ask.is_none(), "有多个待回答请求");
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
                self.record(core, entry, None).await?;
            }
            Event::Completed {
                interrupted,
                error,
                result,
            } => {
                if self.turn.is_empty() {
                    return Ok(());
                }
                if let Some(text) = result {
                    self.record(
                        core,
                        json!({"kind":"assistant","id":format!("{}:result",self.turn),"text":text}),
                        None,
                    )
                    .await?;
                }
                if interrupted {
                    self.stopped = true;
                }
                self.finish(core, &error).await?;
            }
            Event::Usage(usage) => {
                self.row.view.settings.usage = Some(usage);
                self.publish(core);
            }
            Event::Config(config) => {
                let a = self.agent.as_mut().ok_or_else(|| anyhow!("连接不可用"))?;
                a.config(&config);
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
                core.db.upsert(self.id(), rows.clone()).await?;
                self.timeline(core, rows, None);
            }
            Event::Delta {
                kind,
                item,
                text: delta,
            } => {
                if delta.is_empty() || self.turn.is_empty() {
                    return Ok(());
                }
                let id = format!("{}:{kind}:{item}", self.turn);
                let index = self
                    .partial
                    .iter()
                    .position(|entry| entry.id == id)
                    .unwrap_or_else(|| {
                        self.partial.push(tedr_protocol::timeline::Entry {
                            id,
                            kind: kind.into(),
                            text: String::new(),
                            name: None,
                            status: None,
                            time: None,
                            call_id: None,
                            image: None,
                        });
                        self.partial.len() - 1
                    });
                let row = &mut self.partial[index];
                row.text.push_str(&delta);
                let output = json!(row);
                self.timeline(core, vec![output], None);
            }
        }
        Ok(())
    }
}
