//! Tauri commands for connectors.
//! Registered in lib.rs. Request/response
//! payloads are camelCase, matching the existing command structs.

use crate::db::repositories::Repositories;
use crate::domain::types::AppError;
use serde::{Deserialize, Serialize};

use super::{
    begin_connect, begin_connect_github, begin_connect_linear, disconnect, emit_connectors_changed,
    linear, list_accounts_resilient, notion,
    policy::{self, ScopeBundle},
    ConnectFlow, ConnectorAccount, ConnectorProvider, NotionConnectFlow, SelectedTeamDto,
};

/// Presentation-free connector policy. Additive command: older frontend/native
/// pairs keep their existing command shapes, while current React reads all
/// authorization-relevant catalog data from this projection.
#[tauri::command]
pub fn connectors_policy() -> policy::ConnectorPolicyCatalog {
    policy::catalog()
}

#[tauri::command]
pub async fn connectors_list(app: tauri::AppHandle) -> Result<Vec<ConnectorAccount>, AppError> {
    list_accounts_resilient(&app).await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorsConnectRequest {
    /// Bundle names: "gmail_read" | "gmail_draft" | "gmail_send" |
    /// "calendar_events" | "linear_read" | "linear_write". Every bundle must
    /// belong to the requested provider.
    pub scopes: Vec<String>,
    /// Existing account identity for a reconnect or incremental scope
    /// escalation: the account EMAIL for Google, the ACCOUNT ID (workspace
    /// id) for Linear.
    #[serde(default)]
    pub login_hint: Option<String>,
    /// "google" | "linear". Absent means "google": the field predates
    /// multi-provider support and older frontends never send it.
    #[serde(default)]
    pub provider: Option<String>,
}

#[tauri::command]
pub async fn connectors_connect(
    app: tauri::AppHandle,
    flow: tauri::State<'_, ConnectFlow>,
    request: ConnectorsConnectRequest,
) -> Result<ConnectorAccount, AppError> {
    let provider = parse_provider(request.provider.as_deref())?;
    let bundles = parse_bundles(&request.scopes)?;
    validate_bundle_providers(&bundles, provider)?;
    let _operation = flow.begin_operation()?;
    let account = match provider {
        ConnectorProvider::Google => {
            begin_connect(&app, &flow, &bundles, request.login_hint.as_deref()).await?
        }
        ConnectorProvider::Linear => {
            begin_connect_linear(&app, &flow, &bundles, request.login_hint.as_deref()).await?
        }
        ConnectorProvider::Github => {
            begin_connect_github(&app, &flow, &bundles, request.login_hint.as_deref()).await?
        }
        ConnectorProvider::Notion => {
            return Err(AppError::new(
                "connector_provider_invalid",
                "Notion uses its dedicated connect flow.",
            ));
        }
    };
    Ok(account)
}

/// Connect "GitHub (via gh)" on its own when the GitHub CLI is signed in and
/// no GitHub account exists. Runs when Plugins opens; never errors the page.
#[tauri::command]
pub async fn connectors_github_cli_detect(
    app: tauri::AppHandle,
) -> Result<Option<ConnectorAccount>, AppError> {
    match super::connect_github_cli(&app, super::github_cli::ConnectMode::Automatic).await {
        Ok(account) => Ok(account),
        Err(error) => {
            tracing::warn!(error_code = %error.code, "github cli detection failed");
            Ok(None)
        }
    }
}

/// The "Connect with GitHub CLI" button: connects through gh and turns the
/// automatic connection back on.
#[tauri::command]
pub async fn connectors_github_cli_connect(
    app: tauri::AppHandle,
) -> Result<Option<ConnectorAccount>, AppError> {
    super::connect_github_cli(&app, super::github_cli::ConnectMode::Explicit).await
}

#[tauri::command]
pub fn connectors_cancel_connect(flow: tauri::State<'_, ConnectFlow>) -> Result<(), AppError> {
    super::cancel_connect(&flow);
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorsDisconnectRequest {
    pub account_id: String,
    /// Also ask the provider to revoke the grant after removing local custody.
    #[serde(default)]
    pub revoke: bool,
}

#[tauri::command]
pub async fn connectors_disconnect(
    app: tauri::AppHandle,
    request: ConnectorsDisconnectRequest,
) -> Result<super::DisconnectOutcome, AppError> {
    disconnect(&app, &request.account_id, request.revoke).await
}

#[tauri::command]
pub async fn notion_connector_status(
    app: tauri::AppHandle,
) -> Result<notion::NotionConnectionStatus, AppError> {
    notion::status(&app).await
}

#[tauri::command]
pub async fn notion_connector_connect(
    app: tauri::AppHandle,
    flow: tauri::State<'_, NotionConnectFlow>,
) -> Result<notion::NotionConnection, AppError> {
    let connection = notion::connect(&app, &flow).await?;
    emit_connectors_changed(&app);
    Ok(connection)
}

#[tauri::command]
pub fn notion_connector_cancel_connect(
    flow: tauri::State<'_, NotionConnectFlow>,
) -> Result<(), AppError> {
    flow.cancel();
    Ok(())
}

#[tauri::command]
pub async fn notion_connector_disconnect(app: tauri::AppHandle) -> Result<(), AppError> {
    notion::disconnect(&app).await?;
    emit_connectors_changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn notion_connector_list_tools(
    app: tauri::AppHandle,
) -> Result<notion::NotionToolInventory, AppError> {
    notion::list_tools(&app).await
}

// --- Linear teams --------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorsLinearTeamsRequest {
    /// Linear account id (the workspace id).
    pub account_id: String,
}

/// The workspace's teams for the selection UI, live from Linear. A rejected
/// access token is force-refreshed once and the listing retried, matching
/// the Google retry-once convention.
#[tauri::command]
pub async fn connectors_linear_teams(
    app: tauri::AppHandle,
    request: ConnectorsLinearTeamsRequest,
) -> Result<LinearTeamsDto, AppError> {
    let repos = crate::commands::repositories(&app).await?;
    require_linear_account(&repos, &request.account_id).await?;
    let token = super::linear_access_token(&app, &request.account_id).await?;
    let listing = match linear::list_teams(&token).await {
        Ok(listing) => listing,
        Err(linear::LinearApiError::Unauthorized) => {
            let token = super::force_refresh_linear_access_token(&app, &request.account_id).await?;
            linear::list_teams(&token).await.map_err(AppError::from)?
        }
        Err(error) => return Err(error.into()),
    };
    Ok(LinearTeamsDto {
        teams: listing
            .teams
            .into_iter()
            .map(|team| SelectedTeamDto {
                id: team.id,
                key: team.key,
                name: team.name,
            })
            .collect(),
        truncated: listing.truncated,
    })
}

/// The live team listing for the selection dialog. `truncated` means the
/// pagination cap cut the listing short, so the UI must not present it as
/// the complete team inventory.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinearTeamsDto {
    pub teams: Vec<SelectedTeamDto>,
    pub truncated: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorsSelectedTeamsSetRequest {
    /// Linear account id (the workspace id).
    pub account_id: String,
    /// The full desired team set; replaces the stored selection wholesale.
    pub teams: Vec<SelectedTeamDto>,
}

/// Replace the account's selected-team set. The selection is Clovy's own
/// authorization boundary (Linear has no teams-scoped grant), so it must
/// never be empty: an empty set would make every team query answer nothing
/// while looking connected.
#[tauri::command]
pub async fn connectors_selected_teams_set(
    app: tauri::AppHandle,
    request: ConnectorsSelectedTeamsSetRequest,
) -> Result<ConnectorAccount, AppError> {
    let repos = crate::commands::repositories(&app).await?;
    require_linear_account(&repos, &request.account_id).await?;
    let teams = validate_selected_teams(&request.teams)?;
    let records: Vec<crate::db::repositories::SelectedTeamRecord> = teams
        .into_iter()
        .map(|team| crate::db::repositories::SelectedTeamRecord {
            team_id: team.id,
            team_key: team.key,
            team_name: team.name,
        })
        .collect();
    repos
        .set_selected_teams(&request.account_id, &records)
        .await?;
    super::emit_connectors_changed(&app);
    let record = repos
        .get_connector_account(&request.account_id)
        .await?
        .ok_or_else(linear_account_not_found)?;
    super::account_dto(&repos, record).await
}

fn linear_account_not_found() -> AppError {
    AppError::new(
        "connector_account_not_found",
        "That Linear workspace is not connected.",
    )
}

/// The account must exist AND be a Linear row: a Google email passed as the
/// account id must not pass the existence check and then hit Linear APIs.
async fn require_linear_account(repos: &Repositories, account_id: &str) -> Result<(), AppError> {
    let record = repos.get_connector_account(account_id).await?;
    match record {
        Some(record) if record.provider == ConnectorProvider::Linear.as_str() => Ok(()),
        _ => Err(linear_account_not_found()),
    }
}

// --- Routine trust modes -----------------------------------------------------

fn parse_bundles(names: &[String]) -> Result<Vec<ScopeBundle>, AppError> {
    if names.is_empty() {
        return Err(AppError::new(
            "connector_unknown_scope_bundle",
            "At least one scope bundle is required.",
        ));
    }
    names
        .iter()
        .map(|name| {
            ScopeBundle::from_name(name).ok_or_else(|| {
                AppError::new(
                    "connector_unknown_scope_bundle",
                    format!("Unknown scope bundle \"{name}\"."),
                )
            })
        })
        .collect()
}

/// Parse the connect request's provider field. Absent means Google (the
/// field predates multi-provider support); anything else must name a known
/// provider exactly.
fn parse_provider(value: Option<&str>) -> Result<ConnectorProvider, AppError> {
    match value {
        None => Ok(ConnectorProvider::Google),
        Some(value) => match value.trim() {
            "google" => Ok(ConnectorProvider::Google),
            "linear" => Ok(ConnectorProvider::Linear),
            "github" => Ok(ConnectorProvider::Github),
            _ => Err(AppError::new(
                "connector_unknown_provider",
                format!("Unknown connector provider \"{value}\"."),
            )),
        },
    }
}

/// Every requested bundle must belong to the provider being connected: a
/// mixed request would silently drop the foreign bundles' scopes from the
/// consent screen while the caller believes they were granted.
fn validate_bundle_providers(
    bundles: &[ScopeBundle],
    provider: ConnectorProvider,
) -> Result<(), AppError> {
    for bundle in bundles {
        if bundle.provider() != provider {
            return Err(AppError::new(
                "connector_scope_provider_mismatch",
                format!(
                    "Scope bundle \"{}\" does not belong to the {} connector.",
                    bundle.name(),
                    provider.as_str()
                ),
            ));
        }
    }
    Ok(())
}

/// Validate a selected-teams payload: non-empty, every field non-blank
/// (trimmed), deduplicated by team id preserving first-seen order. Returns
/// the cleaned (trimmed, deduped) set to persist.
fn validate_selected_teams(teams: &[SelectedTeamDto]) -> Result<Vec<SelectedTeamDto>, AppError> {
    if teams.is_empty() {
        return Err(AppError::new(
            "connector_teams_required",
            "Select at least one team.",
        ));
    }
    let mut cleaned: Vec<SelectedTeamDto> = Vec::with_capacity(teams.len());
    for team in teams {
        let id = team.id.trim();
        let key = team.key.trim();
        let name = team.name.trim();
        if id.is_empty() || key.is_empty() || name.is_empty() {
            return Err(AppError::new(
                "connector_teams_invalid",
                "Team entries need an id, key, and name.",
            ));
        }
        if cleaned.iter().any(|existing| existing.id == id) {
            continue;
        }
        cleaned.push(SelectedTeamDto {
            id: id.to_string(),
            key: key.to_string(),
            name: name.to_string(),
        });
    }
    Ok(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(name: &str) -> ScopeBundle {
        ScopeBundle::from_name(name).expect("known bundle")
    }

    #[test]
    fn parses_known_bundles_and_rejects_unknown() {
        let bundles = parse_bundles(&["gmail_read".to_string(), "calendar_events".to_string()])
            .expect("known bundles");
        assert_eq!(
            bundles,
            vec![bundle("gmail_read"), bundle("calendar_events")]
        );

        let error = parse_bundles(&["gmail_everything".to_string()]).unwrap_err();
        assert_eq!(error.code, "connector_unknown_scope_bundle");
        let error = parse_bundles(&[]).unwrap_err();
        assert_eq!(error.code, "connector_unknown_scope_bundle");
    }

    #[test]
    fn provider_parsing_defaults_to_google_and_rejects_unknown() {
        // Absent field: requests that predate multi-provider are Google.
        assert_eq!(parse_provider(None).unwrap(), ConnectorProvider::Google);
        assert_eq!(
            parse_provider(Some("google")).unwrap(),
            ConnectorProvider::Google
        );
        assert_eq!(
            parse_provider(Some("linear")).unwrap(),
            ConnectorProvider::Linear
        );
        assert_eq!(
            parse_provider(Some("github")).unwrap(),
            ConnectorProvider::Github
        );
        let error = parse_provider(Some("jira")).unwrap_err();
        assert_eq!(error.code, "connector_unknown_provider");
        assert!(error.message.contains("\"jira\""));
        assert_eq!(
            parse_provider(Some("")).unwrap_err().code,
            "connector_unknown_provider"
        );
    }

    #[test]
    fn bundle_provider_mismatch_is_rejected_both_ways() {
        // A Google bundle cannot ride a Linear connect...
        let error = validate_bundle_providers(
            &[bundle("linear_read"), bundle("gmail_read")],
            ConnectorProvider::Linear,
        )
        .unwrap_err();
        assert_eq!(error.code, "connector_scope_provider_mismatch");
        assert!(error.message.contains("\"gmail_read\""));
        assert!(error.message.contains("linear"));
        // ...nor a Linear bundle a Google connect.
        let error = validate_bundle_providers(&[bundle("linear_write")], ConnectorProvider::Google)
            .unwrap_err();
        assert_eq!(error.code, "connector_scope_provider_mismatch");
        // Matching sets pass for both providers.
        assert!(validate_bundle_providers(
            &[bundle("gmail_read"), bundle("calendar_events")],
            ConnectorProvider::Google
        )
        .is_ok());
        assert!(validate_bundle_providers(
            &[bundle("linear_read"), bundle("linear_write")],
            ConnectorProvider::Linear
        )
        .is_ok());
        assert!(validate_bundle_providers(
            &[bundle("github_read"), bundle("github_write")],
            ConnectorProvider::Github
        )
        .is_ok());
        // A GitHub bundle cannot ride a non-GitHub connect.
        let error = validate_bundle_providers(&[bundle("github_read")], ConnectorProvider::Google)
            .unwrap_err();
        assert_eq!(error.code, "connector_scope_provider_mismatch");
    }

    fn team(id: &str, key: &str, name: &str) -> SelectedTeamDto {
        SelectedTeamDto {
            id: id.to_string(),
            key: key.to_string(),
            name: name.to_string(),
        }
    }

    #[test]
    fn selected_teams_payload_validation() {
        // Empty set: the selection is Clovy's authorization boundary and must
        // never be cleared to nothing.
        assert_eq!(
            validate_selected_teams(&[]).unwrap_err().code,
            "connector_teams_required"
        );
        // Blank fields (after trimming) are rejected.
        for invalid in [
            team(" ", "ENG", "Engineering"),
            team("team-1", "", "Engineering"),
            team("team-1", "ENG", "  "),
        ] {
            assert_eq!(
                validate_selected_teams(&[invalid]).unwrap_err().code,
                "connector_teams_invalid"
            );
        }
        // Dedupe by id keeps the first entry and its order; fields come back
        // trimmed.
        let cleaned = validate_selected_teams(&[
            team(" team-2 ", " DES ", " Design "),
            team("team-1", "ENG", "Engineering"),
            team("team-2", "DES2", "Design again"),
        ])
        .expect("valid payload");
        assert_eq!(cleaned.len(), 2);
        assert_eq!(cleaned[0].id, "team-2");
        assert_eq!(cleaned[0].key, "DES");
        assert_eq!(cleaned[0].name, "Design");
        assert_eq!(cleaned[1].id, "team-1");
    }
}
