use std::fmt;

/// What went wrong between tedr and an Agent process.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentError {
    /// Another client holds the session.
    Occupied,
    /// The Agent is still shutting the session down.
    Closing,
    Login,
    /// The process ended or its pipe broke.
    Disconnected,
    Timeout,
    HandshakeTimeout,
    RestoreTimeout,
    WorkspaceTrust,
    CursorServices,
    Identity,
    /// The message may have been accepted; it must not be sent again.
    Unconfirmed,
    Stopped,
    Rejected(String),
}
impl AgentError {
    /// Agents only report these conditions as prose, so this is the one place that reads it.
    pub fn reply(message: &str) -> Self {
        let lower = message.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
        if has(&["active writer", "live local writer"]) {
            Self::Occupied
        } else if lower.starts_with("thread ") && lower.contains(" is closing") {
            Self::Closing
        } else if has(&["workspace trust required"]) {
            Self::WorkspaceTrust
        } else if has(&[
            "unauthorized",
            "login required",
            "sign in",
            "401",
            "refresh token",
        ]) {
            Self::Login
        } else {
            Self::Rejected(message.to_owned())
        }
    }
    pub fn of(error: &anyhow::Error) -> Option<&Self> {
        error.downcast_ref()
    }
}
impl fmt::Display for AgentError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Occupied => "此会话正在其他客户端中使用",
            Self::Closing => "Agent 正在关闭此会话，请稍后重试",
            Self::Login => "请先登录 Agent",
            Self::Disconnected => "Agent 连接已断开",
            Self::Timeout => "Agent 请求超时",
            Self::HandshakeTimeout => "Agent 初始化超时，草稿已保留",
            Self::RestoreTimeout => "Agent 恢复会话超时，草稿已保留",
            Self::WorkspaceTrust => "Cursor 未接受当前工作区的信任设置",
            Self::CursorServices => "Cursor 会话服务初始化失败，请检查网络和登录状态",
            Self::Identity => "Agent 未确认会话身份，已阻止发送",
            // The desktop recognises this word (protocol/src/control.rs).
            Self::Unconfirmed => "unconfirmed",
            Self::Stopped => "已停止",
            Self::Rejected(message) => message,
        })
    }
}
impl std::error::Error for AgentError {}
