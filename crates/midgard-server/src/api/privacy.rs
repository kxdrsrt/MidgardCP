//! Data protection: download your data, delete your account (both need a fresh password or 2FA confirmation), and
//! staff deletion on request (permission `accounts.delete`). What is removed and what stays: `midgard_store::privacy`.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum_extra::extract::cookie::CookieJar;
use midgard_store::accounts;
use midgard_store::privacy::{self, Deleted};
use serde::Deserialize;
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use super::admin::{Staff, audit};
use super::auth::require_reauth;
use super::{ApiError, ApiResult, Authed, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";

fn refused(d: &Deleted) -> ApiError {
    match d {
        Deleted::DeliveriesOpen(_) => ApiError::conflict("deliveries_open"),
        Deleted::Staff => ApiError::conflict("account_is_staff"),
        _ => ApiError::not_found(),
    }
}

/// Everything MidgardCP keeps about you as a JSON download (GDPR art. 15/20); needs a fresh confirmation.
#[utoipa::path(get, path = "/me/export", tag = "account", operation_id = "data_export",
    responses((status = OK, body = Object, description = "JSON file (`Content-Disposition: attachment`)"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`reauth_required` (confirm with `/auth/reauth` first)")))]
pub async fn export(
    State(st): State<AppState>,
    ip: ClientIp,
    auth: Authed,
) -> ApiResult<impl IntoResponse> {
    require_reauth(&auth)?;
    let mut data = privacy::export(&st.pg, auth.account.id).await?;
    data["exported_at"] = json!(
        time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default()
    );
    data["note"] = json!(
        "Game data (characters, items, game logs) lives in the realm databases; ask the team for it. Secrets such as \
         password hashes and 2FA keys are not part of the export."
    );
    accounts::audit(
        &st.pg,
        Some(auth.account.id),
        "account.exported",
        None,
        None,
        ip.0,
        json!({}),
    )
    .await?;
    let day = time::OffsetDateTime::now_utc().date();
    let body = serde_json::to_vec_pretty(&data)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/json".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"midgardcp-data-{day}.json\""),
            ),
        ],
        body,
    ))
}

#[derive(Deserialize, ToSchema)]
pub struct DeleteBody {
    /// Must be `true`: the client asked and the player confirmed.
    confirm: bool,
}

/// Deletes your web account (GDPR art. 17); needs a fresh confirmation. Signs you out everywhere.
#[utoipa::path(post, path = "/me/delete", tag = "account", operation_id = "account_delete", request_body = DeleteBody,
    responses((status = NO_CONTENT, description = "Deleted; the session cookie is cleared"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`reauth_required`"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`deliveries_open` (rewards on their way into the game; wait until they arrive), `account_is_staff` (an administrator removes your roles first)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`confirm_required`")))]
pub async fn delete_me(
    State(st): State<AppState>,
    ip: ClientIp,
    auth: Authed,
    jar: CookieJar,
    Json(b): Json<DeleteBody>,
) -> ApiResult<impl IntoResponse> {
    require_reauth(&auth)?;
    if !b.confirm {
        return Err(ApiError::bad("confirm_required"));
    }
    let id = auth.account.id;
    let picture = auth.account.avatar.clone();
    match privacy::delete(&st.pg, id).await? {
        Deleted::Done(former) => {
            super::avatar::remove(&st, picture.as_deref()).await;
            accounts::audit(
                &st.pg,
                Some(id),
                "account.deleted",
                Some(&id.to_string()),
                None,
                ip.0,
                json!({ "by": "owner" }),
            )
            .await?;
            let m = crate::mail::account_deleted_mail(&former.locale, &former.display_name);
            st.api.mailer.send(&former.email, m);
            Ok((jar.add(st.api.clear_cookie()), StatusCode::NO_CONTENT))
        }
        other => Err(refused(&other)),
    }
}

#[derive(Deserialize, ToSchema)]
pub struct StaffDeleteBody {
    /// Why (e.g. "deletion request by e-mail, 2026-11-26"); in the audit log.
    reason: String,
}

/// Deletes a web account on the player's request (permission `accounts.delete`; not staff, not yourself).
#[utoipa::path(post, path = "/admin/accounts/{id}/delete", tag = "admin", operation_id = "admin_account_delete",
    params(("id" = String, Path, description = "Web account id")), request_body = StaffDeleteBody,
    responses((status = NO_CONTENT, description = "Deleted"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`accounts.delete`), `not_on_yourself`, `rank_too_low`"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such account, or deleted already"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`deliveries_open`, `account_is_staff`"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`reason_required`")))]
pub async fn admin_delete(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<Uuid>,
    Json(b): Json<StaffDeleteBody>,
) -> ApiResult<StatusCode> {
    s.need("accounts.delete")?;
    let reason = b.reason.trim();
    if !(3..=500).contains(&reason.chars().count()) {
        return Err(ApiError::bad("reason_required"));
    }
    s.may_act_on(&st, id).await?;
    match privacy::delete(&st.pg, id).await? {
        Deleted::Done(former) => {
            audit(
                &st,
                &s,
                "admin.account_deleted",
                &id.to_string(),
                None,
                ip,
                json!({ "reason": reason }),
            )
            .await?;
            let m = crate::mail::account_deleted_mail(&former.locale, &former.display_name);
            st.api.mailer.send(&former.email, m);
            Ok(StatusCode::NO_CONTENT)
        }
        other => Err(refused(&other)),
    }
}
