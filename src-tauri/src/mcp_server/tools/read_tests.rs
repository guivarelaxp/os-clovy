use super::{call, ActivityAccess, ReadTools, ToolCtx, ToolGroup, TurnBinding};
use crate::llm::cli::CliKind;
use crate::mcp_server::tests::{data, notes_pool};
use serde_json::json;

#[tokio::test]
async fn unbound_and_attended_chat_reads() {
    let data = data(notes_pool().await, ActivityAccess::Off);
    let repo = crate::agent_sessions::AgentRepository::new(data.notes.clone());
    let session = repo
        .create_session_in_profile(
            "Attended read fixture",
            "test",
            crate::agent_sessions::AgentSafetyMode::Sandboxed,
            None,
            &data.profile,
        )
        .await
        .unwrap();
    let run = repo.create_run(&session.id, "test", None).await.unwrap();
    let chat = TurnBinding {
        authority: crate::domain::turn_authority::TurnAuthority::new(),
        wire_names: None,
        data_partition: crate::agent_sessions::run_partition::resolve(
            &data.notes,
            &session.id,
            &run.id,
        )
        .await
        .unwrap(),
        session_id: session.id,
        run_id: run.id,
        cli: CliKind::Claude,
        safety_mode: crate::agent_sessions::AgentSafetyMode::Sandboxed,
        attended: true,
        surface: "chat".into(),
    };
    for binding in [None, Some(&chat)] {
        let ctx = ToolCtx {
            binding,
            ..ToolCtx::unbound(&data)
        };
        assert!(ReadTools
            .catalog(&ctx)
            .await
            .iter()
            .any(|tool| tool["name"] == "get_note"));
        assert_eq!(
            call(&ctx, "get_note", &json!({"id":"note-roadmap"}))
                .await
                .unwrap()["id"],
            "note-roadmap"
        );
    }
}

#[tokio::test]
async fn activity_stage6_linked_results_wait_approval_repetition_and_revocation() {
    use crate::activity::sources::Source;
    use crate::mcp_server::tests::{month_fixture, month_range};
    let (_dir, mut host) = month_fixture().await;
    crate::mcp_server::tests::link_test_source(&mut host);
    let ctx = ToolCtx::unbound(&host);
    let value = call(&ctx, "get_agent_productivity", &month_range())
        .await
        .unwrap();
    let agent = &value["agents"][0];
    assert_eq!(agent["executionMs"], 300);
    assert_eq!(agent["waitingMs"], 100);
    assert_eq!(agent["approvals"], 1);
    assert_eq!(agent["interventions"], 1);
    assert_eq!(agent["completed"], 1);
    assert_eq!(agent["delivered"], 0);
    assert_eq!(agent["attempts"], 2);
    let rework = call(&ctx, "get_rework_analysis", &month_range())
        .await
        .unwrap();
    assert_eq!(rework["reopened"], 1);
    assert_eq!(rework["repetitions"], 1);
    assert!(!rework.to_string().contains("private-task"));
    let history = call(&ctx, "get_project_history", &month_range())
        .await
        .unwrap();
    let fact = history["facts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "reopened")
        .unwrap();
    let mut args = month_range();
    args["reference"] = fact["reference"].clone();
    let available = call(&ctx, "get_activity_evidence", &args).await.unwrap();
    assert_eq!(available["evidence"]["kind"], "reopened");
    let ActivityAccess::Linked { scope, .. } = &mut host.activity else {
        unreachable!()
    };
    scope.disable(Source::Zeron);
    assert_eq!(
        call(&ToolCtx::unbound(&host), "get_activity_evidence", &args)
            .await
            .unwrap(),
        json!({"state":"unavailable"})
    );
}
