//! Read-only discovery of the vault configured in Clovy.
use super::{ToolCtx, ToolGroup};
use crate::domain::types::AppError;
use futures_util::future::BoxFuture;
use serde_json::{json, Value};
pub struct VaultTools;
impl ToolGroup for VaultTools {
    fn owns(&self, name: &str) -> bool {
        name == "get_obsidian_vault"
    }
    fn descriptors(&self, _ctx: &ToolCtx<'_>) -> Vec<Value> {
        vec![
            json!({"name":"get_obsidian_vault","description":"Discover the configured Obsidian vault. Discovery does not authorize writes.","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true,"openWorldHint":false,"idempotentHint":true}}),
        ]
    }
    fn call<'a>(
        &'a self,
        ctx: &'a ToolCtx<'a>,
        _name: &'a str,
        _arguments: &'a Value,
    ) -> BoxFuture<'a, Result<Value, AppError>> {
        Box::pin(async move { discover(ctx) })
    }
}
pub(super) fn discover(ctx: &ToolCtx<'_>) -> Result<Value, AppError> {
    let app = ctx.app.ok_or_else(|| {
        AppError::new("mcp_app_unavailable", "The Obsidian vault is unavailable.")
    })?;
    vault_result(crate::obsidian::discovery_for_app(app))
}
pub(crate) fn vault_result(
    discovery: Result<crate::obsidian::ObsidianDiscovery, AppError>,
) -> Result<Value, AppError> {
    serde_json::to_value(discovery?)
        .map_err(|error| AppError::new("agent_tool_response_invalid", error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vault_result_preserves_discovery_contract_for_test_vault() {
        let vault = tempfile::tempdir().unwrap();
        std::fs::create_dir(vault.path().join(".obsidian")).unwrap();
        let path = vault.path().canonicalize().unwrap();
        let result = vault_result(Ok(crate::obsidian::ObsidianDiscovery {
            connected: true,
            available: true,
            vault: Some(crate::obsidian::ObsidianDiscoveryVault {
                name: "Test vault".into(),
                path: Some(path.to_str().unwrap().into()),
            }),
        }))
        .unwrap();
        assert_eq!(
            result,
            json!({"connected":true,"available":true,"vault":{"name":"Test vault","path":path}})
        );
        let unavailable = vault_result(Ok(crate::obsidian::ObsidianDiscovery {
            connected: true,
            available: false,
            vault: Some(crate::obsidian::ObsidianDiscoveryVault {
                name: "Test vault".into(),
                path: None,
            }),
        }))
        .unwrap();
        assert!(unavailable["vault"].get("path").is_none());
    }
}
