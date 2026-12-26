use super::{Action, Reply, merge, run_action};
use super::{Agent, Sandbox, launch::launch};

#[test]
fn prompt_is_one_positional_argument_for_each_cli() {
    let prompt = "检查 'a b'\n$HOME; echo literal";
    for (agent, bin) in [
        (Agent::Codex, "codex"),
        (Agent::Pi, "pi"),
        (Agent::Cursor, "cursor-agent"),
    ] {
        let Some(Action::Run { argv, cwd, .. }) = launch(
            agent,
            Sandbox::ReadOnly,
            "configured",
            "",
            Some("/tmp/a b"),
            prompt,
        ) else {
            panic!("expected run")
        };
        let mut expected = vec![bin, "--model", "configured"];
        if agent == Agent::Codex {
            expected.extend(["--sandbox", "read-only"]);
        }
        expected.push(prompt);
        assert_eq!(argv, expected);
        assert_eq!(cwd.as_deref(), Some("/tmp/a b"));
    }
}

#[test]
fn options_are_separate_from_task_and_custom_commands_preserve_quotes() {
    let Some(Action::Run { argv, .. }) =
        launch(Agent::Codex, Sandbox::Default, "", "", None, "--help")
    else {
        panic!()
    };
    assert_eq!(argv, ["codex", "--", "--help"]);
    let Some(Action::Run { argv, .. }) = launch(
        Agent::Custom,
        Sandbox::Workspace,
        "ignored",
        "fixture 'a b'",
        None,
        "",
    ) else {
        panic!()
    };
    assert_eq!(argv, ["fixture", "a b"]);
    assert!(launch(Agent::Pi, Sandbox::Default, "--other", "", None, "abc").is_none());
    assert!(launch(Agent::Pi, Sandbox::Default, "", "", None, " ").is_none());
    assert!(
        launch(
            Agent::Codex,
            Sandbox::Default,
            "",
            "",
            None,
            &"a".repeat(8193)
        )
        .is_none()
    );
}

#[test]
fn queued_ack_does_not_restore_or_resend() {
    assert_eq!(merge("next", Some("previous"), &Reply::Queued), None);
}

#[test]
fn uncertain_delivery_restores_before_new_text() {
    let restored = merge("next", Some("first"), &Reply::Unconfirmed);
    assert_eq!(restored.as_deref(), Some("first\nnext"));
    assert_eq!(merge("next", Some("first"), &Reply::Submitted), None);
    assert_eq!(
        merge("first", Some("first"), &Reply::Failed("x".into())),
        None
    );
}

#[test]
fn only_completed_upload_appends_the_returned_remote_path() {
    let reply = Reply::Uploaded("/tmp/a b.txt".into());
    assert_eq!(
        merge("new draft", None, &reply).as_deref(),
        Some("new draft /tmp/a b.txt")
    );
    assert_eq!(merge("", None, &reply).as_deref(), Some("/tmp/a b.txt"));
    assert_eq!(merge("new draft", None, &Reply::Unconfirmed), None);
    assert_eq!(merge("new draft", None, &Reply::Failed("x".into())), None);
}

#[test]
fn run_preserves_quoted_arguments_and_rejects_partial_commands() {
    let Some(Action::Run { argv, cwd, .. }) = run_action("fixture 'two words'", "") else {
        panic!("missing run action");
    };
    assert_eq!(argv, ["fixture", "two words"]);
    assert_eq!(cwd, None);
    for command in ["", "fixture 'unfinished", "a\nb", "a\0b"] {
        assert!(run_action(command, "").is_none());
    }
}
#[test]
fn separate_machine_models() {
    let mut c = super::Controls::default();
    c.agents.insert("a".into(), "pi".into());
    c.sync_machine(Some("a"));
    assert!(c.agent == super::Agent::Pi);
    c.models.insert(c.model_key(), "provider/deepseek".into());
    c.sync_machine(Some("b"));
    assert!(c.agent == super::Agent::Codex);
    assert_eq!(c.model(), "");
    c.sync_machine(Some("a"));
    assert_eq!(c.model(), "provider/deepseek");
}

#[test]
fn cursor_preference_is_only_restored_in_automation() {
    let mut c = super::Controls::default();
    assert_eq!(Agent::Cursor.provider(), Some("cursor"));
    c.agents.insert("a".into(), "cursor".into());
    c.sync_machine(Some("a"));
    assert_eq!(c.agent == Agent::Cursor, cfg!(feature = "automation"));
    if !cfg!(feature = "automation") {
        assert!(c.agent == Agent::Codex);
    }
}
