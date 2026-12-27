use super::{events::Event, *};
pub(super) fn event(v: &V) -> Event {
    let method = text(&v["type"]);
    match method {
        "extension_ui_request" => Event::interaction(method, &v["id"], v),
        "agent_end" if v["willRetry"] != true => Event::completed(text(&v["error"])),
        "message_update" => {
            let x = &v["assistantMessageEvent"];
            Event::delta(x["type"] == "thinking_delta", text(&x["delta"]), "")
        }
        "tool_execution_start" | "tool_execution_end" => Event::tool(method, v),
        _ => Event::Ignore,
    }
}

impl Agent {
    pub(super) async fn open_pi(&mut self, native: Option<&str>) -> Result<()> {
        let result = if let Some(id) = native {
            self.pipe
                .call("pi:switch_session", json!({"sessionPath":id}))
                .await?
        } else {
            self.pipe.call("pi:new_session", json!({})).await?
        };
        ensure!(result["cancelled"] != true, "Pi 取消切换");
        self.pi_state().await?;
        Ok(())
    }
    async fn pi_state(&mut self) -> Result<()> {
        let v = self.pipe.call("pi:get_state", json!({})).await?;
        let path = text(&v["sessionFile"]);
        ensure!(
            self.native.is_empty() || self.native == path,
            "Pi 会话已改变"
        );
        self.native = path.into();
        let model = &v["model"];
        self.settings.model = model["id"]
            .as_str()
            .zip(model["provider"].as_str())
            .map(|(id, p)| format!("{p}/{id}"));
        self.settings.thinking = v["thinkingLevel"].as_str().map(str::to_owned);
        Ok(())
    }
    pub(super) async fn configure_pi(&mut self, field: &str, value: &str) -> Result<()> {
        if field == "model" {
            let (provider, id) = value
                .split_once('/')
                .ok_or_else(|| anyhow::anyhow!("Pi 需要 provider/modelId"))?;
            self.pipe
                .call("pi:set_model", json!({"provider":provider,"modelId":id}))
                .await?;
        } else {
            ensure!(field == "thinking");
            self.pipe
                .call("pi:set_thinking_level", json!({"level":value}))
                .await?;
        }
        self.pi_state().await?;
        ensure!(
            (if field == "model" {
                &self.settings.model
            } else {
                &self.settings.thinking
            })
            .as_deref()
                == Some(value),
            "Pi 未确认设置"
        );
        return Ok(());
    }
    pub(super) async fn send_pi(&mut self, message: &str, images: Vec<V>) -> Result<()> {
        self.pipe
            .call("pi:prompt", json!({"message":message,"images":images}))
            .await?;
        Ok(())
    }
    pub(super) async fn interrupt_pi(&self) -> Result<()> {
        self.pipe.call("pi:abort", json!({})).await?;
        Ok(())
    }
}
