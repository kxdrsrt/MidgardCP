//! Role editor (permission `roles.manage`): custom roles next to the built-in `admin`, `gm` and `support`.
//!
//! Rules (docs/04-security.md §4): `admin` and `*` are fixed; built-in roles can be changed but not deleted; a role
//! somebody holds is not deleted. Without `*`, a role must rank below your own and may only hold permissions you
//! hold yourself, so nobody can create a role that outranks or out-permits them.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use midgard_store::roles::{self, PERMISSIONS};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use super::admin::{Staff, audit, reason};
use super::{ApiError, ApiResult, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";

#[derive(Serialize, ToSchema)]
pub struct PermissionList {
    /// Every permission a role can hold.
    permissions: Vec<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct NewRoleBody {
    /// `a-z`, digits, `_`, `-`; starts with a letter, at most 32 characters.
    id: String,
    name: String,
    /// 1–999; staff act only on accounts whose highest rank is below their own.
    rank: i32,
    permissions: Vec<String>,
    reason: String,
}

#[derive(Deserialize, ToSchema)]
pub struct RoleBody {
    name: String,
    rank: i32,
    permissions: Vec<String>,
    reason: String,
}

#[derive(Deserialize, ToSchema)]
pub struct RoleReasonBody {
    reason: String,
}

/// Every permission that can be given to a role.
#[utoipa::path(get, path = "/admin/permissions", tag = "admin",
    responses((status = OK, body = PermissionList, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission")))]
pub async fn permissions(s: Staff) -> ApiResult<Json<PermissionList>> {
    s.need("roles.manage")?;
    Ok(Json(PermissionList {
        permissions: PERMISSIONS.iter().map(|p| (*p).to_string()).collect(),
    }))
}

/// Checks name, rank and permissions against the rules; returns the trimmed name and a sorted permission list.
fn checked(
    s: &Staff,
    name: &str,
    rank: i32,
    permissions: &[String],
) -> ApiResult<(String, Vec<String>)> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(ApiError::bad("role_name_invalid"));
    }
    if !(1..=999).contains(&rank) {
        return Err(ApiError::bad("rank_invalid"));
    }
    if !s.is_super() && rank >= s.grants.rank {
        return Err(ApiError::forbidden("rank_too_low"));
    }
    let mut perms: Vec<String> = Vec::new();
    for p in permissions {
        if !PERMISSIONS.contains(&p.as_str()) {
            return Err(ApiError::bad("permission_invalid"));
        }
        if !s.grants.has(p) {
            return Err(ApiError::forbidden("permission_not_yours"));
        }
        if !perms.contains(p) {
            perms.push(p.clone());
        }
    }
    perms.sort();
    Ok((name.to_string(), perms))
}

/// Creates a custom role.
#[utoipa::path(post, path = "/admin/roles", tag = "admin", operation_id = "role_create", request_body = NewRoleBody,
    responses((status = CREATED, description = "Created"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission, rank or a permission you don't hold"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "The id is taken"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Id, name, rank, permission or reason invalid")))]
pub async fn create(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(b): Json<NewRoleBody>,
) -> ApiResult<StatusCode> {
    s.need("roles.manage")?;
    let why = reason(&b.reason)?;
    let valid_id = b.id.len() <= 32
        && b.id.starts_with(|c: char| c.is_ascii_lowercase())
        && b.id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-');
    if !valid_id {
        return Err(ApiError::bad("role_id_invalid"));
    }
    let (name, perms) = checked(&s, &b.name, b.rank, &b.permissions)?;
    if !roles::save(&st.pg, &b.id, &name, b.rank, &perms, true).await? {
        return Err(ApiError::conflict("role_exists"));
    }
    audit(
        &st,
        &s,
        "admin.role_created",
        &b.id,
        None,
        ip,
        json!({ "reason": why, "name": name, "rank": b.rank, "permissions": perms }),
    )
    .await?;
    Ok(StatusCode::CREATED)
}

/// Changes a role's name, rank and permissions (not `admin`).
#[utoipa::path(put, path = "/admin/roles/{id}", tag = "admin", operation_id = "role_update", request_body = RoleBody,
    params(("id" = String, Path, description = "Role id")),
    responses((status = NO_CONTENT, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission, rank, a permission you don't hold, or the admin role"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Name, rank, permission or reason invalid")))]
pub async fn update(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<String>,
    Json(b): Json<RoleBody>,
) -> ApiResult<StatusCode> {
    s.need("roles.manage")?;
    let why = reason(&b.reason)?;
    if id == "admin" {
        return Err(ApiError::forbidden("admin_role_fixed"));
    }
    let all = roles::detailed(&st.pg).await?;
    let old = all
        .iter()
        .find(|r| r.id == id)
        .ok_or_else(ApiError::not_found)?;
    if !s.is_super() && old.rank >= s.grants.rank {
        return Err(ApiError::forbidden("rank_too_low"));
    }
    let (name, perms) = checked(&s, &b.name, b.rank, &b.permissions)?;
    if !roles::save(&st.pg, &id, &name, b.rank, &perms, false).await? {
        return Err(ApiError::not_found());
    }
    audit(
        &st,
        &s,
        "admin.role_changed",
        &id,
        None,
        ip,
        json!({ "reason": why, "from": { "name": old.name, "rank": old.rank, "permissions": old.permissions },
                "to": { "name": name, "rank": b.rank, "permissions": perms } }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes a custom role that nobody holds.
#[utoipa::path(delete, path = "/admin/roles/{id}", tag = "admin", operation_id = "role_delete", request_body = RoleReasonBody,
    params(("id" = String, Path, description = "Role id")),
    responses((status = NO_CONTENT, description = "Deleted"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission, rank or a built-in role"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "Accounts still hold the role"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Reason missing")))]
pub async fn delete(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<String>,
    Json(b): Json<RoleReasonBody>,
) -> ApiResult<StatusCode> {
    s.need("roles.manage")?;
    let why = reason(&b.reason)?;
    let all = roles::detailed(&st.pg).await?;
    let old = all
        .iter()
        .find(|r| r.id == id)
        .ok_or_else(ApiError::not_found)?;
    if old.builtin {
        return Err(ApiError::forbidden("role_builtin"));
    }
    if !s.is_super() && old.rank >= s.grants.rank {
        return Err(ApiError::forbidden("rank_too_low"));
    }
    if old.members > 0 {
        return Err(ApiError::conflict("role_in_use"));
    }
    if !roles::delete(&st.pg, &id).await? {
        return Err(ApiError::conflict("role_in_use"));
    }
    audit(
        &st,
        &s,
        "admin.role_deleted",
        &id,
        None,
        ip,
        json!({ "reason": why, "name": old.name, "permissions": old.permissions }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
