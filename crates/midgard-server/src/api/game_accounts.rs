//! Game accounts of the signed-in web account, per realm. The owner always comes from the session, never from the
//! request body (FluxCP issue #416).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use midgard_rathena::RealmPools;
use midgard_rathena::accounts as game;
use midgard_store::accounts;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{ApiError, ApiResult, Authed, ClientIp, Limits, Problem};
use crate::app::AppState;

#[derive(Serialize, utoipa::ToSchema)]
pub struct RealmView {
    id: String,
    name: String,
    /// How web inbox items reach this realm: `none`, `rodex` (mail to a character) or `claim` (courier NPC).
    delivery: String,
    /// Game accounts one master account may have in this realm.
    max_game_accounts: u32,
}

/// Configured and enabled realms.
#[utoipa::path(get, path = "/realms", tag = "realms", responses((status = OK, body = Vec<RealmView>, description = "Success")))]
pub async fn realms(State(st): State<AppState>) -> Json<Vec<RealmView>> {
    Json(
        st.api
            .config
            .realms
            .iter()
            .filter(|r| r.enabled)
            .map(|r| RealmView {
                id: r.id.clone(),
                name: r.name.clone(),
                delivery: match r.delivery {
                    midgard_core::DeliveryMode::None => "none",
                    midgard_core::DeliveryMode::Rodex => "rodex",
                    midgard_core::DeliveryMode::Claim => "claim",
                }
                .into(),
                max_game_accounts: st.api.config.security.max_game_accounts_per_realm,
            })
            .collect(),
    )
}

pub(super) fn realm<'a>(
    st: &'a AppState,
    id: &str,
) -> ApiResult<(&'a midgard_core::RealmConfig, &'a RealmPools)> {
    let cfg = st
        .api
        .config
        .realm(id)
        .filter(|r| r.enabled)
        .ok_or_else(ApiError::not_found)?;
    let pools = st.api.realms.get(id).ok_or_else(ApiError::not_found)?;
    Ok((cfg, pools))
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct GameAccountView {
    account_id: u32,
    userid: String,
    /// `M`, `F`.
    sex: String,
    /// Blocked or banned for a while.
    blocked: bool,
    last_login: Option<String>,
    characters: i64,
    online: bool,
    created_by_cp: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct GameAccountRef {
    account_id: u32,
    userid: String,
    /// Credits from the old FluxCP that this link just booked to the web account.
    #[serde(skip_serializing_if = "Option::is_none")]
    imported_credits: Option<i64>,
}

/// Game accounts of this web account in a realm.
#[utoipa::path(operation_id = "list_game_accounts", get, path = "/me/realms/{realm}/game-accounts", tag = "game-accounts", params(("realm" = String, Path, description = "Realm id from the configuration")), responses((status = OK, body = Vec<GameAccountView>, description = "Success"), (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in or wrong credentials"), (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found"), (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable or read-only")))]
pub async fn list(
    State(st): State<AppState>,
    auth: Authed,
    Path(realm_id): Path<String>,
) -> ApiResult<Json<Vec<GameAccountView>>> {
    let (_, pools) = realm(&st, &realm_id)?;
    let links = accounts::links(&st.pg, auth.account.id, &realm_id).await?;
    let ids: Vec<i32> = links.iter().map(|l| l.game_account_id).collect();
    let infos = game::info(&pools.read, &ids).await?;
    Ok(Json(
        infos
            .into_iter()
            .map(|info| {
                let created_by_cp = links
                    .iter()
                    .any(|l| l.game_account_id as u32 == info.account_id && l.created_by_cp);
                GameAccountView {
                    account_id: info.account_id,
                    userid: info.userid,
                    sex: info.sex,
                    blocked: info.blocked,
                    last_login: info.last_login,
                    characters: info.characters,
                    online: info.online,
                    created_by_cp,
                }
            })
            .collect(),
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct CreateBody {
    userid: String,
    password: String,
    sex: String,
}

/// Creates a new game account in the realm (needs a confirmed e-mail address).
#[utoipa::path(operation_id = "create_game_account", post, path = "/me/realms/{realm}/game-accounts", tag = "game-accounts", params(("realm" = String, Path, description = "Realm id from the configuration")), request_body = CreateBody, responses((status = CREATED, body = GameAccountRef, description = "Created"), (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in or wrong credentials"), (status = FORBIDDEN, body = Problem, content_type = "application/problem+json", description = "Not allowed (see `code`)"), (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found"), (status = CONFLICT, body = Problem, content_type = "application/problem+json", description = "Conflict (see `code`)"), (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)"), (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit, see `Retry-After`"), (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable or read-only")))]
pub async fn create(
    State(st): State<AppState>,
    ip: ClientIp,
    auth: Authed,
    Path(realm_id): Path<String>,
    Json(b): Json<CreateBody>,
) -> ApiResult<(StatusCode, Json<GameAccountRef>)> {
    let (cfg, pools) = realm(&st, &realm_id)?;
    if !auth.account.email_verified {
        return Err(ApiError::forbidden("email_not_verified"));
    }
    let write = pools.write.as_ref().ok_or(ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "realm_read_only",
    ))?;
    let existing = accounts::links(&st.pg, auth.account.id, &realm_id).await?;
    if existing.len() as u32 >= st.api.config.security.max_game_accounts_per_realm {
        return Err(ApiError::conflict("game_account_limit"));
    }
    Limits::check(
        &st.api.limits.link_account,
        format!("create:{}:{realm_id}", auth.account.id),
    )?;
    let sex = match b.sex.as_str() {
        "M" | "m" => 'M',
        "F" | "f" => 'F',
        _ => return Err(ApiError::bad("sex_invalid")),
    };
    let id = game::create(
        write,
        cfg.password_scheme,
        b.userid.trim(),
        &b.password,
        sex,
        &auth.account.email,
        crate::signup::reserved_id(
            &st,
            auth.account.id,
            Some(auth.account.master_no),
            &realm_id,
        )
        .await,
    )
    .await?;
    if !accounts::add_link(
        &st.pg,
        auth.account.id,
        &realm_id,
        id as i32,
        b.userid.trim(),
        true,
    )
    .await?
    {
        tracing::error!(realm = %realm_id, account_id = id, "new game account already linked elsewhere");
        return Err(ApiError::conflict("already_linked"));
    }
    accounts::audit(
        &st.pg,
        Some(auth.account.id),
        "game_account.created",
        Some(&id.to_string()),
        Some(&realm_id),
        ip.0,
        json!({ "userid": b.userid.trim() }),
    )
    .await?;
    super::admin::sync_role_groups(&st, auth.account.id, false, None).await;
    Ok((
        StatusCode::CREATED,
        Json(GameAccountRef {
            account_id: id,
            userid: b.userid.trim().to_string(),
            imported_credits: None,
        }),
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct LinkBody {
    userid: String,
    password: String,
}

/// Links an existing game account; proven with its game password.
#[utoipa::path(operation_id = "link_game_account", post, path = "/me/realms/{realm}/game-accounts/link", tag = "game-accounts", params(("realm" = String, Path, description = "Realm id from the configuration")), request_body = LinkBody, responses((status = OK, body = GameAccountRef, description = "Success"), (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in or wrong credentials"), (status = FORBIDDEN, body = Problem, content_type = "application/problem+json", description = "Not allowed (see `code`)"), (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found"), (status = CONFLICT, body = Problem, content_type = "application/problem+json", description = "Conflict (see `code`)"), (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)"), (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit, see `Retry-After`")))]
pub async fn link(
    State(st): State<AppState>,
    ip: ClientIp,
    auth: Authed,
    Path(realm_id): Path<String>,
    Json(b): Json<LinkBody>,
) -> ApiResult<Json<GameAccountRef>> {
    let (cfg, pools) = realm(&st, &realm_id)?;
    if !auth.account.email_verified {
        return Err(ApiError::forbidden("email_not_verified"));
    }
    // Validate first: only real user ids become limiter keys (bounded memory).
    game::check_userid(b.userid.trim())?;
    Limits::check(
        &st.api.limits.link_account,
        format!("link:{}:{realm_id}", auth.account.id),
    )?;
    Limits::check(
        &st.api.limits.link_account,
        format!(
            "link-name:{realm_id}:{}",
            b.userid.trim().to_ascii_lowercase()
        ),
    )?;
    let existing = accounts::links(&st.pg, auth.account.id, &realm_id).await?;
    if existing.len() as u32 >= st.api.config.security.max_game_accounts_per_realm {
        return Err(ApiError::conflict("game_account_limit"));
    }
    let Some((id, userid)) = game::check_login(
        &pools.read,
        cfg.password_scheme,
        b.userid.trim(),
        &b.password,
    )
    .await?
    else {
        accounts::audit(
            &st.pg,
            Some(auth.account.id),
            "game_account.link_failed",
            None,
            Some(&realm_id),
            ip.0,
            json!({ "userid": b.userid.trim() }),
        )
        .await?;
        return Err(ApiError::unauthorized("invalid_game_credentials"));
    };
    if !accounts::add_link(
        &st.pg,
        auth.account.id,
        &realm_id,
        id as i32,
        &userid,
        false,
    )
    .await?
    {
        return Err(ApiError::conflict("already_linked"));
    }
    accounts::audit(
        &st.pg,
        Some(auth.account.id),
        "game_account.linked",
        Some(&id.to_string()),
        Some(&realm_id),
        ip.0,
        json!({ "userid": userid }),
    )
    .await?;
    super::admin::sync_role_groups(&st, auth.account.id, false, None).await;
    let imported_credits = match midgard_store::fluxcp::claim(
        &st.pg,
        &realm_id,
        id as i32,
        auth.account.id,
    )
    .await
    {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(realm = %realm_id, account_id = id, error = %e, "FluxCP credits not booked");
            None
        }
    };
    Ok(Json(GameAccountRef {
        account_id: id,
        userid,
        imported_credits,
    }))
}
