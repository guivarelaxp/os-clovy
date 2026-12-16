use super::{ActivityAccess, McpData, ToolCtx};
use crate::approval_broker::testing::TestBroker;
use serde_json::json;

#[tokio::test]
async fn unbound_gateway_calls_require_a_turn_and_are_not_listed() {
    let broker = TestBroker::new([]).await;
    let data = McpData {
        notes: broker.pool().clone(),
        profile: "default".into(),
        activity: ActivityAccess::Off,
        now: chrono::Utc::now(),
    };
    let ctx = ToolCtx::unbound(&data);
    for name in ["mcp_linear_create_issue", "mcp_linear_list_issues"] {
        assert_eq!(
            super::call(&ctx, name, &json!({})).await.unwrap_err().code,
            "turn_required"
        );
        assert!(!super::descriptors(&ctx)
            .await
            .iter()
            .any(|tool| tool["name"] == name));
    }
}

#[tokio::test]
async fn legacy_server_never_enters_the_managed_gateway() {
    use super::{gateway::GATEWAY, ToolGroup};
    use crate::llm::cli::CliKind;
    let broker = TestBroker::new([]).await;
    let binding = broker.turn(CliKind::Claude, true).await;
    let data = crate::mcp_server::tests::data(broker.pool().clone(), ActivityAccess::Off);
    sqlx::query::query("INSERT INTO agent_mcp_servers(id,name,enabled,transport,command,created_at,updated_at) VALUES('old','private',1,'stdio','nonexistent','now','now')").execute(&data.notes).await.unwrap();
    let ctx = ToolCtx {
        binding: Some(&binding),
        broker: Some(broker.broker()),
        ..ToolCtx::unbound(&data)
    };
    assert!(GATEWAY.owns("mcp_linear_create_issue"));
    assert!(!GATEWAY.owns("mcp_private_send"));
    assert!(GATEWAY.catalog(&ctx).await.is_empty());
    assert!(super::call(&ctx, "mcp_private_send", &json!({}))
        .await
        .is_err());
    assert!(broker.requests().is_empty());
}
