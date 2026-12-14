//! Optional, installation-local exchange. No automatic discovery or file I/O.
pub(crate) mod batches;
#[cfg(test)]
mod tests;
mod trace;

use super::{
    settings::ActivitySettings,
    store::{ActivityStore, StoreError},
    timeline, ActivityState,
};
use crate::domain::types::AppError;
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, State};

type Span = (i64, i64);
fn invalid() -> StoreError {
    std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "Invalid or outdated Trace selection",
    )
    .into()
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "action", deny_unknown_fields)]
pub enum Request {
    List,
    Undo {
        id: String,
    },
    Preview {
        #[serde(flatten)]
        selection: Selection,
    },
    Confirm {
        #[serde(flatten)]
        selection: Selection,
        token: String,
    },
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    csv: String,
    device: String,
    time_zone: String,
    from: String,
    to: String,
}
impl Selection {
    fn range(&self) -> Result<Span, StoreError> {
        let zone = self
            .time_zone
            .parse::<chrono_tz::Tz>()
            .map_err(|_| invalid())?;
        let parse = |s: &str| {
            NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M")
                .ok()
                .and_then(|time| zone.from_local_datetime(&time).single())
                .map(|t| t.timestamp_millis())
                .ok_or_else(invalid)
        };
        let range = (parse(&self.from)?, parse(&self.to)?);
        if self.device.trim().is_empty()
            || self.device.len() > 128
            || self.device.chars().any(char::is_control)
            || range.0 >= range.1
        {
            return Err(invalid());
        }
        Ok(range)
    }
}
pub(crate) async fn execute(
    store: &ActivityStore,
    settings: &ActivitySettings,
    profile: &str,
    now: DateTime<Utc>,
    request: Request,
    authorized: impl Fn() -> bool,
) -> Result<Value, StoreError> {
    if !settings.enabled || !authorized() {
        return Err(invalid());
    }
    let write = matches!(request, Request::Confirm { .. } | Request::Undo { .. });
    let mut tx = if write {
        store.pool().begin_with("BEGIN IMMEDIATE").await?
    } else {
        store.pool().begin().await?
    };
    let floor = settings.detail_floor(now).timestamp_millis();
    let result = match request {
        Request::List => batches::list(&mut tx, settings, floor).await?,
        Request::Undo { id } => batches::undo(&mut tx, &id).await?,
        action => {
            let (selection, token) = match action {
                Request::Preview { selection } => (selection, None),
                Request::Confirm { selection, token } => (selection, Some(token)),
                _ => unreachable!(),
            };
            let (a, b) = selection.range()?;
            let parsed = trace::parse(&selection.csv, (a, b), settings)?;
            let range = (a.max(floor), b.min(now.timestamp_millis()));
            let plan = batches::compare(&mut tx, settings, range, parsed).await?;
            let fingerprint = plan.token(&selection, profile, settings);
            if let Some(token) = token {
                if plan.seconds() == 0 && plan.denied == 0 && plan.previous {
                    json!({"addedSeconds":0})
                } else if fingerprint != token {
                    return Err(invalid());
                } else {
                    plan.save(&mut tx, &selection).await?
                }
            } else {
                plan.preview(fingerprint)
            }
        }
    };
    if !authorized() {
        return Err(invalid());
    }
    if write {
        tx.commit().await?
    } else {
        tx.rollback().await?
    }
    Ok(result)
}

#[tauri::command]
pub async fn activity_trace(
    app: AppHandle,
    state: State<'_, ActivityState>,
    request: Request,
) -> Result<Value, AppError> {
    let error = || {
        AppError::new(
            "activity_trace_failed",
            "Review the selection and current activity permissions.",
        )
    };
    let shared = state.shared().ok_or_else(error)?;
    // A preview may never open, initialize or migrate the activity database.
    let store = shared.store().ok_or_else(error)?;
    let settings = shared.settings();
    let profile = crate::commands::active_profile(&app);
    let checking = matches!(request, Request::Preview { .. } | Request::Confirm { .. });
    let write = matches!(request, Request::Confirm { .. } | Request::Undo { .. });
    let result = execute(&store, &settings, &profile, Utc::now(), request, || {
        (!checking || !shared.manual_pause())
            && shared.settings() == settings
            && crate::commands::active_profile(&app) == profile
    })
    .await
    .map_err(|_| error())?;
    if write {
        let _ = app.emit(
            timeline::TIMELINE_EVENT,
            json!({"changed":true,"privacy":true}),
        );
    }
    Ok(result)
}
