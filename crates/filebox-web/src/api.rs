//! HTTP API handlers mapped onto daemon RPC methods.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::header::{HeaderValue, SET_COOKIE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use filebox_ipc::methods::*;
use filebox_ipc::protocol::{RpcRequest, RpcResponse};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::auth::{constant_time_eq, cookie_value, LOGIN_LOCKOUT, SESSION_COOKIE, SESSION_TTL};
use crate::error::WebError;
use crate::server::WebState;

static NEXT_RPC_ID: AtomicU64 = AtomicU64::new(1);

fn ok_json(data: Value) -> Response {
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "data": data,
        })),
    )
        .into_response()
}

fn next_rpc_id() -> u64 {
    loop {
        let id = NEXT_RPC_ID.fetch_add(1, Ordering::Relaxed);
        if id != 0 {
            return id;
        }
    }
}

async fn dispatch(
    state: &Arc<WebState>,
    method: &'static str,
    params: Value,
) -> Result<Value, WebError> {
    let backend = state.backend.clone();
    let id = next_rpc_id();
    let request = RpcRequest::new(id, method, Some(params));
    let response = tokio::task::spawn_blocking(move || backend.dispatch(&request))
        .await
        .map_err(|_| {
            WebError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL",
                "daemon task failed",
            )
        })?;
    match response {
        RpcResponse {
            error: Some(error), ..
        } => Err(WebError::from_rpc(error)),
        RpcResponse {
            result: Some(result),
            ..
        } => Ok(result),
        _ => Err(WebError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL",
            "daemon returned an empty response",
        )),
    }
}

fn parse_body(body: &Bytes) -> Result<Map<String, Value>, WebError> {
    if body.is_empty() {
        return Ok(Map::new());
    }
    let value: Value = serde_json::from_slice(body).map_err(|_| {
        WebError::new(
            StatusCode::BAD_REQUEST,
            "PARSE_ERROR",
            "request body is not valid JSON",
        )
    })?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(WebError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_PARAMS",
            "request body must be a JSON object",
        )),
    }
}

fn params_with_id(body: &Bytes, field: &str, value: String) -> Result<Value, WebError> {
    let mut map = parse_body(body)?;
    map.insert(field.to_string(), Value::String(value));
    Ok(Value::Object(map))
}

async fn call_authed(
    state: &Arc<WebState>,
    headers: &HeaderMap,
    method: &'static str,
    params: Value,
) -> Result<Response, WebError> {
    state.require_session(headers)?;
    let data = dispatch(state, method, params).await?;
    Ok(ok_json(data))
}

// ---- Auth ----

pub(crate) async fn login(
    State(state): State<Arc<WebState>>,
    body: Bytes,
) -> Result<Response, WebError> {
    let map = parse_body(&body)?;
    let candidate = map
        .get("token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| {
            WebError::new(
                StatusCode::BAD_REQUEST,
                "INVALID_PARAMS",
                "token is required",
            )
        })?
        .to_string();

    let now = Instant::now();
    let locked = {
        let mut limiter = state.limiter.lock().unwrap_or_else(|e| e.into_inner());
        limiter.check(now)
    };
    if let Err(remaining) = locked {
        return Err(WebError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            format!(
                "too many failed login attempts; retry in {} seconds",
                remaining.as_secs().max(1)
            ),
        ));
    }

    if !constant_time_eq(&candidate, &state.token) {
        let delay = {
            let mut limiter = state.limiter.lock().unwrap_or_else(|e| e.into_inner());
            limiter.record_failure(Instant::now())
        };
        if delay >= LOGIN_LOCKOUT {
            return Err(WebError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMITED",
                "too many failed login attempts; locked for 5 minutes",
            ));
        }
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        return Err(WebError::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHENTICATED",
            "invalid web token",
        ));
    }

    {
        let mut limiter = state.limiter.lock().unwrap_or_else(|e| e.into_inner());
        limiter.record_success();
    }
    let session_id = {
        let mut sessions = state.sessions.lock().unwrap_or_else(|e| e.into_inner());
        sessions.create(Instant::now())
    };
    let cookie = format!(
        "{SESSION_COOKIE}={session_id}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}",
        SESSION_TTL.as_secs()
    );
    let mut response = ok_json(json!({ "expires_in_secs": SESSION_TTL.as_secs() }));
    response.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_str(&cookie).map_err(|_| {
            WebError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL",
                "failed to build session cookie",
            )
        })?,
    );
    Ok(response)
}

pub(crate) async fn logout(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Result<Response, WebError> {
    if let Some(session_id) = cookie_value(&headers, SESSION_COOKIE) {
        state
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&session_id);
    }
    let mut response = ok_json(json!({}));
    response.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_static("filebox_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"),
    );
    Ok(response)
}

// ---- System ----

pub(crate) async fn system_ping(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, SYSTEM_PING, json!({})).await
}

pub(crate) async fn system_app_info(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, SYSTEM_APP_INFO, json!({})).await
}

pub(crate) async fn system_shutdown(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, WebError> {
    state.require_session(&headers)?;
    let params = parse_body(&body).map(Value::Object)?;
    let data = dispatch(&state, SYSTEM_SHUTDOWN, params).await?;
    Ok(ok_json(data))
}

// ---- Vaults ----

pub(crate) async fn vault_list(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, VAULT_LIST, json!({})).await
}

pub(crate) async fn vault_create(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, WebError> {
    state.require_session(&headers)?;
    let params = Value::Object(parse_body(&body)?);
    let data = dispatch(&state, VAULT_CREATE, params).await?;
    Ok(ok_json(data))
}

pub(crate) async fn vault_register(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, WebError> {
    state.require_session(&headers)?;
    let params = Value::Object(parse_body(&body)?);
    let data = dispatch(&state, VAULT_REGISTER, params).await?;
    Ok(ok_json(data))
}

pub(crate) async fn vault_import(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, WebError> {
    state.require_session(&headers)?;
    let params = Value::Object(parse_body(&body)?);
    let data = dispatch(&state, VAULT_IMPORT, params).await?;
    Ok(ok_json(data))
}

pub(crate) async fn vault_unlock(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Result<Response, WebError> {
    let params = params_with_id(&body, "vault_id", id)?;
    call_authed(&state, &headers, VAULT_UNLOCK, params).await
}

pub(crate) async fn vault_lock(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, VAULT_LOCK, json!({ "vault_id": id })).await
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct RemoveQuery {
    #[serde(default)]
    delete_data: Option<bool>,
}

pub(crate) async fn vault_remove(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<RemoveQuery>,
) -> Result<Response, WebError> {
    call_authed(
        &state,
        &headers,
        VAULT_REMOVE,
        json!({
            "vault_id": id,
            "delete_data": query.delete_data.unwrap_or(false),
        }),
    )
    .await
}

pub(crate) async fn vault_usage(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, VAULT_USAGE, json!({ "vault_id": id })).await
}

pub(crate) async fn vault_status(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, VAULT_STATUS, json!({ "vault_id": id })).await
}

// ---- Mounts ----

pub(crate) async fn mount_list(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, MOUNT_LIST, json!({})).await
}

pub(crate) async fn mount_mount(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, WebError> {
    state.require_session(&headers)?;
    let params = Value::Object(parse_body(&body)?);
    let data = dispatch(&state, MOUNT_MOUNT, params).await?;
    Ok(ok_json(data))
}

#[derive(Debug, Deserialize)]
pub(crate) struct MountCandidatesQuery {
    vault_id: String,
}

pub(crate) async fn mount_candidates(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    Query(query): Query<MountCandidatesQuery>,
) -> Result<Response, WebError> {
    call_authed(
        &state,
        &headers,
        MOUNT_CANDIDATES,
        json!({ "vault_id": query.vault_id }),
    )
    .await
}

pub(crate) async fn mount_unmount(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, MOUNT_UNMOUNT, json!({ "mount_id": id })).await
}

// ---- Keys ----

fn default_export_path(data_dir: &Path, vault_id: &str) -> String {
    let safe: String = vault_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let safe = if safe.is_empty() {
        "vault".to_string()
    } else {
        safe
    };
    data_dir
        .join("exports")
        .join(format!("{safe}.fbkey"))
        .to_string_lossy()
        .into_owned()
}

pub(crate) async fn key_export(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Result<Response, WebError> {
    state.require_session(&headers)?;
    let mut map = parse_body(&body)?;
    map.insert("vault_id".to_string(), Value::String(id.clone()));
    let has_path = map
        .get("out_path")
        .and_then(Value::as_str)
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false);
    if !has_path {
        map.insert(
            "out_path".to_string(),
            Value::String(default_export_path(&state.data_dir, &id)),
        );
    }
    let data = dispatch(&state, KEY_EXPORT, Value::Object(map)).await?;
    Ok(ok_json(data))
}

pub(crate) async fn key_change_password(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Result<Response, WebError> {
    let params = params_with_id(&body, "vault_id", id)?;
    call_authed(&state, &headers, KEY_CHANGE_PASSWORD, params).await
}

// ---- Config / events ----

pub(crate) async fn config_get(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, CONFIG_GET, json!({})).await
}

pub(crate) async fn config_update(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, WebError> {
    state.require_session(&headers)?;
    let params = Value::Object(parse_body(&body)?);
    let data = dispatch(&state, CONFIG_UPDATE, params).await?;
    Ok(ok_json(data))
}

pub(crate) async fn events_subscribe(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, WebError> {
    state.require_session(&headers)?;
    let params = Value::Object(parse_body(&body)?);
    let data = dispatch(&state, EVENTS_SUBSCRIBE, params).await?;
    Ok(ok_json(data))
}

// ---- Sync accounts ----

pub(crate) async fn sync_accounts_list(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, SYNC_ACCOUNTS_LIST, json!({})).await
}

pub(crate) async fn sync_account_add(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, WebError> {
    state.require_session(&headers)?;
    let params = Value::Object(parse_body(&body)?);
    let data = dispatch(&state, SYNC_ACCOUNT_ADD, params).await?;
    Ok(ok_json(data))
}

pub(crate) async fn sync_account_update(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Result<Response, WebError> {
    state.require_session(&headers)?;
    let patch = Value::Object(parse_body(&body)?);
    let params = json!({ "account_id": id, "patch": patch });
    let data = dispatch(&state, SYNC_ACCOUNT_UPDATE, params).await?;
    Ok(ok_json(data))
}

pub(crate) async fn sync_account_remove(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, WebError> {
    call_authed(
        &state,
        &headers,
        SYNC_ACCOUNT_REMOVE,
        json!({ "account_id": id }),
    )
    .await
}

pub(crate) async fn sync_account_test(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, WebError> {
    call_authed(
        &state,
        &headers,
        SYNC_ACCOUNT_TEST,
        json!({ "account_id": id }),
    )
    .await
}

// ---- Sync ----

#[derive(Debug, Default, Deserialize)]
pub(crate) struct SyncListQuery {
    #[serde(default)]
    vault_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct SyncRemoveQuery {
    #[serde(default)]
    delete_state_db: Option<bool>,
}

pub(crate) async fn sync_targets_list(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    Query(query): Query<SyncListQuery>,
) -> Result<Response, WebError> {
    let params = match query.vault_id {
        Some(vault_id) => json!({ "vault_id": vault_id }),
        None => json!({}),
    };
    call_authed(&state, &headers, SYNC_TARGETS_LIST, params).await
}

pub(crate) async fn sync_target_add(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, WebError> {
    state.require_session(&headers)?;
    let params = Value::Object(parse_body(&body)?);
    let data = dispatch(&state, SYNC_TARGET_ADD, params).await?;
    Ok(ok_json(data))
}

pub(crate) async fn sync_target_update(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Result<Response, WebError> {
    state.require_session(&headers)?;
    let patch = Value::Object(parse_body(&body)?);
    let params = json!({ "target_id": id, "patch": patch });
    let data = dispatch(&state, SYNC_TARGET_UPDATE, params).await?;
    Ok(ok_json(data))
}

pub(crate) async fn sync_target_remove(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<SyncRemoveQuery>,
) -> Result<Response, WebError> {
    call_authed(
        &state,
        &headers,
        SYNC_TARGET_REMOVE,
        json!({
            "target_id": id,
            "delete_state_db": query.delete_state_db.unwrap_or(false),
        }),
    )
    .await
}

pub(crate) async fn sync_target_test(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, WebError> {
    call_authed(
        &state,
        &headers,
        SYNC_TARGET_TEST,
        json!({ "target_id": id }),
    )
    .await
}

pub(crate) async fn sync_run(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, SYNC_RUN, json!({ "target_id": id })).await
}

pub(crate) async fn sync_pause(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, SYNC_PAUSE, json!({ "target_id": id })).await
}

pub(crate) async fn sync_resume(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, SYNC_RESUME, json!({ "target_id": id })).await
}

pub(crate) async fn sync_status(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, WebError> {
    call_authed(&state, &headers, SYNC_STATUS, json!({ "target_id": id })).await
}

pub(crate) async fn sync_conflicts(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, WebError> {
    call_authed(
        &state,
        &headers,
        SYNC_CONFLICTS_LIST,
        json!({ "target_id": id }),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn default_export_path_is_sanitized() {
        let path = default_export_path(Path::new("/tmp/filebox/data"), "../weird id");
        assert!(path.contains("exports"));
        assert!(path.ends_with("___weird_id.fbkey"));
        let empty = default_export_path(Path::new("/tmp/data"), "");
        assert!(empty.ends_with("vault.fbkey"));
    }

    #[test]
    fn parse_body_accepts_empty_object_and_rejects_arrays() {
        assert!(parse_body(&Bytes::new()).unwrap().is_empty());
        assert_eq!(
            parse_body(&Bytes::from_static(b"{\"a\":1}")).unwrap()["a"],
            json!(1)
        );
        let err = parse_body(&Bytes::from_static(b"[]")).unwrap_err();
        assert_eq!(err.kind, "INVALID_PARAMS");
        let err = parse_body(&Bytes::from_static(b"{bad")).unwrap_err();
        assert_eq!(err.kind, "PARSE_ERROR");
    }
}
