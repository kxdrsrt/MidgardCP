//! Staff pages: dashboard, account search and detail, locking web accounts, roles, banning game accounts.
//!
//! Rules (docs/04-security.md §4): every route names its permission; staff need 2FA when
//! `security.require_2fa_for_admins` is on; nobody acts on an account whose highest role rank is not below their
//! own (admins with `*` may act on everybody but themselves); every action needs a reason and lands in the audit log.

use axum::Json;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use midgard_rathena::admin as game;
use midgard_rathena::jobs;
use midgard_store::roles::{self, Grants};
use midgard_store::staff;
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::game_accounts::realm;
use super::{ApiError, ApiResult, Authed, ClientIp, Problem};
use crate::app::AppState;
use crate::status::RealmStatus;

/// A signed-in account with at least one role.
pub struct Staff {
    pub auth: Authed,
    pub grants: Grants,
}

impl FromRequestParts<AppState> for Staff {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> ApiResult<Self> {
        let auth = Authed::from_request_parts(parts, st).await?;
        let grants = roles::grants(&st.pg, auth.account.id).await?;
        if !grants.is_staff() {
            return Err(ApiError::forbidden("not_staff"));
        }
        if st.api.config.security.require_2fa_for_admins && !auth.account.has_totp {
            return Err(ApiError::forbidden("staff_needs_2fa"));
        }
        Ok(Self { auth, grants })
    }
}

impl Staff {
    pub(super) fn need(&self, permission: &str) -> ApiResult<()> {
        if self.grants.has(permission) {
            Ok(())
        } else {
            Err(ApiError::forbidden("missing_permission"))
        }
    }

    pub(super) fn is_super(&self) -> bool {
        self.grants.has("*")
    }

    /// May this staff member act on the web account `target`?
    pub(super) async fn may_act_on(&self, st: &AppState, target: Uuid) -> ApiResult<()> {
        if target == self.auth.account.id {
            return Err(ApiError::forbidden("not_on_yourself"));
        }
        if self.is_super() {
            return Ok(());
        }
        if staff::rank(&st.pg, target).await? >= self.grants.rank {
            return Err(ApiError::forbidden("rank_too_low"));
        }
        Ok(())
    }

    pub(crate) fn name(&self) -> &str {
        &self.auth.account.display_name
    }
}

pub(crate) fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_default()
}

pub(crate) fn reason(r: &str) -> ApiResult<String> {
    let r = r.trim();
    if (3..=500).contains(&r.chars().count()) {
        Ok(r.to_string())
    } else {
        Err(ApiError::bad("reason_required"))
    }
}

pub(crate) async fn audit(
    st: &AppState,
    s: &Staff,
    action: &str,
    target: &str,
    realm: Option<&str>,
    ip: ClientIp,
    details: serde_json::Value,
) -> ApiResult<()> {
    crate::discord::staff_action(
        st,
        &s.auth.account.display_name,
        action,
        target,
        realm,
        &details,
    );
    midgard_store::accounts::audit(
        &st.pg,
        Some(s.auth.account.id),
        action,
        Some(target),
        realm,
        ip.0,
        details,
    )
    .await?;
    Ok(())
}

const ERR: &str = "application/problem+json";

// ---------- me ----------

#[derive(Serialize, ToSchema)]
pub struct StaffMe {
    roles: Vec<String>,
    permissions: Vec<String>,
    rank: i32,
}

/// The signed-in account's roles and permissions (empty for players). Drives which staff pages the UI shows.
#[utoipa::path(get, path = "/me/permissions", tag = "admin",
    responses((status = OK, body = StaffMe, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in")))]
pub async fn my_permissions(State(st): State<AppState>, auth: Authed) -> ApiResult<Json<StaffMe>> {
    let g = roles::grants(&st.pg, auth.account.id).await?;
    Ok(Json(StaffMe {
        roles: g.roles,
        permissions: g.permissions,
        rank: g.rank,
    }))
}

// ---------- dashboard ----------

#[derive(Serialize, ToSchema)]
pub struct AuditView {
    at: String,
    actor: Option<String>,
    action: String,
    target: Option<String>,
    realm: Option<String>,
    ip: Option<String>,
    details: serde_json::Value,
}

impl From<staff::AuditRow> for AuditView {
    fn from(a: staff::AuditRow) -> Self {
        Self {
            at: rfc3339(a.at),
            actor: a.actor,
            action: a.action,
            target: a.target,
            realm: a.realm_id,
            ip: a.ip,
            details: a.details,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct Overview {
    realms: Vec<RealmStatus>,
    accounts: i64,
    registered_24h: i64,
    registered_7d: i64,
    locked: i64,
    game_accounts: i64,
    failed_logins_24h: i64,
    recent_staff_actions: Vec<AuditView>,
}

/// Dashboard: realm status, account numbers, recent staff actions.
#[utoipa::path(get, path = "/admin/overview", tag = "admin",
    responses((status = OK, body = Overview, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Not staff, no 2FA or missing permission")))]
pub async fn overview(State(st): State<AppState>, s: Staff) -> ApiResult<Json<Overview>> {
    s.need("admin.dashboard")?;
    let c = staff::counts(&st.pg).await?;
    Ok(Json(Overview {
        realms: st.api.status.snapshot(),
        accounts: c.accounts,
        registered_24h: c.registered_24h,
        registered_7d: c.registered_7d,
        locked: c.locked,
        game_accounts: c.game_accounts,
        failed_logins_24h: c.failed_logins_24h,
        recent_staff_actions: staff::recent_staff_actions(&st.pg, 15)
            .await?
            .into_iter()
            .map(Into::into)
            .collect(),
    }))
}

// ---------- accounts ----------

#[derive(Serialize, ToSchema)]
pub struct AccountSummary {
    id: String,
    email: String,
    display_name: String,
    status: String,
    email_verified: bool,
    has_totp: bool,
    created_at: String,
    roles: Vec<String>,
    /// `realm:userid`.
    game_accounts: Vec<String>,
}

impl From<staff::AccountRow> for AccountSummary {
    fn from(a: staff::AccountRow) -> Self {
        Self {
            id: a.id.to_string(),
            email: a.email,
            display_name: a.display_name,
            status: a.status,
            email_verified: a.email_verified,
            has_totp: a.has_totp,
            created_at: rfc3339(a.created_at),
            roles: a.roles,
            game_accounts: a.game_accounts,
        }
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SearchQuery {
    /// Part of the e-mail address, display name or a linked game user id; empty = newest accounts.
    q: Option<String>,
}

/// Searches web accounts (at most 50).
#[utoipa::path(get, path = "/admin/accounts", tag = "admin", params(SearchQuery),
    responses((status = OK, body = Vec<AccountSummary>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Not staff, no 2FA or missing permission")))]
pub async fn search(
    State(st): State<AppState>,
    s: Staff,
    Query(q): Query<SearchQuery>,
) -> ApiResult<Json<Vec<AccountSummary>>> {
    s.need("accounts.view")?;
    let q = q.q.unwrap_or_default();
    if q.chars().count() > 100 {
        return Err(ApiError::bad("query_too_long"));
    }
    // A game account id (or a master account number written `#12`) finds the master account it belongs to.
    let digits = q.trim().trim_start_matches('#');
    let game_id = if q.trim().starts_with('#') {
        None
    } else {
        digits.parse::<i32>().ok()
    };
    let master_no = digits.parse::<u32>().ok().and_then(|n| {
        if q.trim().starts_with('#') {
            Some(i64::from(n))
        } else {
            midgard_core::ids::master_of(st.api.config.security.game_account_id_base, n)
        }
    });
    Ok(Json(
        staff::search(&st.pg, &q, 50, master_no, game_id)
            .await?
            .into_iter()
            .map(Into::into)
            .collect(),
    ))
}

#[derive(Serialize, ToSchema)]
pub struct GameAccountStaffView {
    realm: String,
    account_id: u32,
    userid: String,
    /// rAthena group (GMs have high groups).
    group_id: i32,
    /// `ok`, `blocked` (permanent), `banned_until` (see `unban_time`), `state_<n>` (other rAthena states),
    /// `unknown` (realm not reachable).
    standing: String,
    unban_time: Option<String>,
    last_login: Option<String>,
    last_ip: Option<String>,
    /// The group the web roles of the owner stand for in this realm (`role_groups`); `None` = not managed.
    expected_group: Option<i32>,
    /// Names for group numbers (`groups` of the realm), for the picker.
    groups: Vec<GroupChoice>,
    characters: Vec<StaffCharView>,
}

#[derive(Serialize, ToSchema)]
pub struct GroupChoice {
    id: i32,
    name: String,
}

fn group_choices(cfg: &midgard_core::RealmConfig) -> Vec<GroupChoice> {
    cfg.groups
        .iter()
        .map(|g| GroupChoice {
            id: g.id,
            name: g.name.clone(),
        })
        .collect()
}

/// The group a set of web roles stands for in a realm: the highest of the mapped ones.
pub(crate) fn wanted_group(cfg: &midgard_core::RealmConfig, roles: &[String]) -> Option<i32> {
    roles
        .iter()
        .filter_map(|r| cfg.role_groups.get(r).copied())
        .max()
}

#[derive(Serialize, ToSchema)]
pub struct StaffCharView {
    name: String,
    class_name: String,
    base_level: u32,
    online: bool,
}

#[derive(Serialize, ToSchema)]
pub struct AccountDetail {
    #[serde(flatten)]
    account: AccountSummary,
    /// Number of the master account: its game accounts have the ids of block `master_no`.
    master_no: i64,
    /// The three game account ids reserved for this master account (the same in every realm).
    reserved_ids: Vec<u32>,
    game: Vec<GameAccountStaffView>,
    audit: Vec<AuditView>,
}

fn standing(a: &game::GameAccountAdmin, now: i64) -> (String, Option<String>) {
    let until = (a.unban_time > now)
        .then(|| {
            OffsetDateTime::from_unix_timestamp(a.unban_time)
                .ok()
                .map(rfc3339)
        })
        .flatten();
    let s = match a.state {
        game::STATE_BLOCKED => "blocked".to_string(),
        0 if until.is_some() => "banned_until".to_string(),
        0 => "ok".to_string(),
        n => format!("state_{n}"),
    };
    (s, until)
}

/// A web account with its game accounts in every realm and its audit trail.
#[utoipa::path(get, path = "/admin/accounts/{id}", tag = "admin",
    params(("id" = String, Path, description = "Web account id")),
    responses((status = OK, body = AccountDetail, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Not staff, no 2FA or missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found")))]
pub async fn account(
    State(st): State<AppState>,
    s: Staff,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<AccountDetail>> {
    s.need("accounts.view")?;
    Ok(Json(account_detail(&st, id).await?))
}

/// A web account with its game accounts and audit trail (also the MCP tool `cp_account`).
pub(crate) async fn account_detail(st: &AppState, id: Uuid) -> ApiResult<AccountDetail> {
    let a = staff::account(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let mut games = Vec::new();
    let expected = |realm: &str| {
        st.api
            .config
            .realms
            .iter()
            .find(|c| c.id == realm)
            .map(|c| (wanted_group(c, &a.roles), group_choices(c)))
            .unwrap_or_default()
    };
    for link in midgard_store::accounts::all_links(&st.pg, id).await? {
        let info = match st.api.realms.get(&link.realm_id) {
            Some(p) => game::game_account(&p.read, link.game_account_id as u32)
                .await
                .ok()
                .flatten(),
            None => None,
        };
        games.push(match info {
            Some(g) => {
                let (standing, until) = standing(&g, now);
                let (expected_group, groups) = expected(&link.realm_id);
                GameAccountStaffView {
                    realm: link.realm_id,
                    account_id: g.account_id,
                    userid: g.userid.clone(),
                    group_id: g.group_id,
                    standing,
                    unban_time: until,
                    last_login: g.last_login.clone(),
                    last_ip: Some(g.last_ip.clone()),
                    expected_group,
                    groups,
                    characters: g
                        .characters
                        .iter()
                        .map(|(name, class, lv, online)| StaffCharView {
                            name: name.clone(),
                            class_name: jobs::job_name(*class)
                                .map_or_else(|| format!("Class {class}"), str::to_string),
                            base_level: *lv,
                            online: *online,
                        })
                        .collect(),
                }
            }
            None => GameAccountStaffView {
                realm: link.realm_id,
                account_id: link.game_account_id as u32,
                userid: link.userid,
                group_id: 0,
                standing: "unknown".into(),
                unban_time: None,
                last_login: None,
                last_ip: None,
                expected_group: None,
                groups: Vec::new(),
                characters: Vec::new(),
            },
        });
    }
    let master_no = midgard_store::accounts::by_id(&st.pg, id)
        .await?
        .map_or(0, |m| m.master_no);
    Ok(AccountDetail {
        account: a.into(),
        master_no,
        reserved_ids: midgard_core::ids::block(
            st.api.config.security.game_account_id_base,
            master_no,
        )
        .map(|b| b.to_vec())
        .unwrap_or_default(),
        game: games,
        audit: staff::audit_for(&st.pg, id, 50)
            .await?
            .into_iter()
            .map(Into::into)
            .collect(),
    })
}

#[derive(Deserialize, ToSchema)]
pub struct LockBody {
    locked: bool,
    reason: String,
}

/// Locks (signs out everywhere, no sign-in) or unlocks a web account.
#[utoipa::path(post, path = "/admin/accounts/{id}/lock", tag = "admin",
    params(("id" = String, Path, description = "Web account id")), request_body = LockBody,
    responses((status = NO_CONTENT, description = "Done"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission, own account or higher rank"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Reason missing")))]
pub async fn lock(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<Uuid>,
    Json(b): Json<LockBody>,
) -> ApiResult<StatusCode> {
    s.need("accounts.lock")?;
    let why = reason(&b.reason)?;
    staff::account(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    s.may_act_on(&st, id).await?;
    staff::set_status(&st.pg, id, b.locked).await?;
    let action = if b.locked {
        "admin.account_locked"
    } else {
        "admin.account_unlocked"
    };
    audit(
        &st,
        &s,
        action,
        &id.to_string(),
        None,
        ip,
        json!({ "reason": why }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
pub struct RolesBody {
    roles: Vec<String>,
    reason: String,
}

#[derive(Serialize, ToSchema)]
pub struct RoleView {
    id: String,
    name: String,
    rank: i32,
    builtin: bool,
    permissions: Vec<String>,
    /// Accounts holding the role.
    members: i64,
}

/// Every role (for the role editor).
#[utoipa::path(get, path = "/admin/roles", tag = "admin",
    responses((status = OK, body = Vec<RoleView>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Not staff")))]
pub async fn role_list(State(st): State<AppState>, s: Staff) -> ApiResult<Json<Vec<RoleView>>> {
    s.need("accounts.view")?;
    Ok(Json(
        roles::detailed(&st.pg)
            .await?
            .into_iter()
            .map(|r| RoleView {
                id: r.id,
                name: r.name,
                rank: r.rank,
                builtin: r.builtin,
                permissions: r.permissions,
                members: r.members,
            })
            .collect(),
    ))
}

/// Sets the roles of a web account. Without `*`, only roles ranked below your own can be given or taken.
#[utoipa::path(put, path = "/admin/accounts/{id}/roles", tag = "admin",
    params(("id" = String, Path, description = "Web account id")), request_body = RolesBody,
    responses((status = NO_CONTENT, description = "Done"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission, own account or rank"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "The last administrator would lose the role"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Unknown role or reason missing")))]
pub async fn set_roles(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<Uuid>,
    Json(b): Json<RolesBody>,
) -> ApiResult<StatusCode> {
    s.need("roles.manage")?;
    let why = reason(&b.reason)?;
    let target = staff::account(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    s.may_act_on(&st, id).await?;
    let all = roles::list(&st.pg).await?;
    let mut wanted: Vec<String> = Vec::new();
    for r in &b.roles {
        let role = all
            .iter()
            .find(|x| &x.id == r)
            .ok_or(ApiError::bad("role_invalid"))?;
        if !s.is_super() && role.rank >= s.grants.rank {
            return Err(ApiError::forbidden("rank_too_low"));
        }
        if !wanted.contains(r) {
            wanted.push(r.clone());
        }
    }
    if !s.is_super() {
        // Roles at or above the actor's rank that the target has stay as they are (may_act_on forbids that case).
        for r in &target.roles {
            if all.iter().any(|x| &x.id == r && x.rank >= s.grants.rank) {
                return Err(ApiError::forbidden("rank_too_low"));
            }
        }
    }
    if target.roles.iter().any(|r| r == "admin")
        && !wanted.iter().any(|r| r == "admin")
        && staff::holders(&st.pg, "admin").await? <= 1
    {
        return Err(ApiError::conflict("last_admin"));
    }
    roles::set_roles(&st.pg, id, &wanted, s.auth.account.id).await?;
    sync_role_groups(&st, id, true, Some(s.auth.account.id)).await;
    audit(
        &st,
        &s,
        "admin.roles_changed",
        &id.to_string(),
        None,
        ip,
        json!({ "reason": why, "from": target.roles, "to": wanted }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- game accounts ----------

/// Brings the game groups of a master account in line with its web roles in the realms that have `role_groups`:
/// an account below the wanted group is raised to it. With `demote` (the roles just changed) one that sits on a mapped
/// group it no longer earns goes down to the wanted group, or to 0 when no role is mapped any more. Groups set by hand
/// that no role stands for are left alone. Failures are logged; the roles are already saved.
pub(crate) async fn sync_role_groups(
    st: &AppState,
    account_id: Uuid,
    demote: bool,
    actor: Option<Uuid>,
) {
    let Ok(Some(account)) = staff::account(&st.pg, account_id).await else {
        return;
    };
    let Ok(links) = midgard_store::accounts::all_links(&st.pg, account_id).await else {
        return;
    };
    for cfg in st
        .api
        .config
        .realms
        .iter()
        .filter(|c| !c.role_groups.is_empty())
    {
        let Some(pools) = st.api.realms.get(&cfg.id) else {
            continue;
        };
        let Some(write) = pools.write.as_ref() else {
            continue;
        };
        let wanted = wanted_group(cfg, &account.roles);
        for link in links.iter().filter(|l| l.realm_id == cfg.id) {
            let id = link.game_account_id as u32;
            let Ok(Some(info)) = game::game_account(&pools.read, id).await else {
                continue;
            };
            let current = info.group_id;
            let mapped = cfg.role_groups.values().any(|g| *g == current);
            let target = match wanted {
                Some(w) if current < w => Some(w),
                Some(w) if demote && current > w && mapped => Some(w),
                None if demote && current != 0 && mapped => Some(0),
                _ => None,
            };
            let Some(to) = target else { continue };
            match game::set_group(write, id, to).await {
                Ok(_) => {
                    let _ = midgard_store::accounts::audit(
                        &st.pg,
                        actor,
                        "admin.game_group_synced",
                        Some(&id.to_string()),
                        Some(&cfg.id),
                        None,
                        json!({ "from": current, "to": to, "roles": account.roles }),
                    )
                    .await;
                }
                Err(e) => {
                    tracing::warn!(realm = %cfg.id, account_id = id, error = %e, "game group not synced")
                }
            }
        }
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct GameSearchQuery {
    /// Part of the game user name, or a game account id; empty = the newest accounts.
    q: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct GameAccountRowView {
    account_id: u32,
    userid: String,
    group_id: i32,
    /// `blocked` for a permanent ban, otherwise `ok`.
    standing: String,
    last_login: Option<String>,
    /// The master account that owns it, if linked.
    owner: Option<String>,
    owner_name: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct GameAccountSearch {
    groups: Vec<GroupChoice>,
    accounts: Vec<GameAccountRowView>,
}

/// Searches the game accounts of a realm, linked or not (at most 50).
#[utoipa::path(get, path = "/admin/realms/{realm}/game-accounts", tag = "admin",
    params(("realm" = String, Path, description = "Realm id"), GameSearchQuery),
    responses((status = OK, body = GameAccountSearch, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown realm"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable")))]
pub async fn game_search(
    State(st): State<AppState>,
    s: Staff,
    Path(realm_id): Path<String>,
    Query(q): Query<GameSearchQuery>,
) -> ApiResult<Json<GameAccountSearch>> {
    s.need("accounts.view")?;
    let q = q.q.unwrap_or_default();
    if q.chars().count() > 100 {
        return Err(ApiError::bad("query_too_long"));
    }
    let (cfg, pools) = realm(&st, &realm_id)?;
    let rows = game::search(&pools.read, &q, 50)
        .await
        .map_err(|_| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable"))?;
    let mut accounts = Vec::new();
    for r in rows {
        let owner = staff::owner_of(&st.pg, &realm_id, r.account_id as i32).await?;
        let owner_name = match owner {
            Some(o) => staff::account(&st.pg, o).await?.map(|a| a.display_name),
            None => None,
        };
        accounts.push(GameAccountRowView {
            account_id: r.account_id,
            userid: r.userid,
            group_id: r.group_id,
            standing: if r.state == game::STATE_BLOCKED {
                "blocked".into()
            } else {
                "ok".into()
            },
            last_login: r.last_login,
            owner: owner.map(|o| o.to_string()),
            owner_name,
        });
    }
    Ok(Json(GameAccountSearch {
        groups: group_choices(cfg),
        accounts,
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct GroupBody {
    /// rAthena group id, 0 to 9999.
    group_id: i32,
    reason: String,
}

/// Sets the group of a game account (counts at its next login). Groups from `gm_group_min` up (and taking an
/// account out of one) need an administrator.
#[utoipa::path(put, path = "/admin/realms/{realm}/game-accounts/{account_id}/group", tag = "admin",
    params(("realm" = String, Path, description = "Realm id"), ("account_id" = u32, Path, description = "Game account id")),
    request_body = GroupBody,
    responses((status = NO_CONTENT, description = "Done"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission or rank"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Reason missing or group out of range"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable or read-only")))]
pub async fn set_game_group(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path((realm_id, account_id)): Path<(String, u32)>,
    Json(b): Json<GroupBody>,
) -> ApiResult<StatusCode> {
    s.need("game.groups")?;
    let why = reason(&b.reason)?;
    if !(0..=9999).contains(&b.group_id) {
        return Err(ApiError::bad("group_invalid"));
    }
    let (cfg, pools) = realm(&st, &realm_id)?;
    let info = game::game_account(&pools.read, account_id)
        .await
        .map_err(|_| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable"))?
        .ok_or_else(ApiError::not_found)?;
    if !s.is_super() {
        if info.group_id >= cfg.gm_group_min || b.group_id >= cfg.gm_group_min {
            return Err(ApiError::forbidden("rank_too_low"));
        }
        if let Some(owner) = staff::owner_of(&st.pg, &realm_id, account_id as i32).await? {
            s.may_act_on(&st, owner).await?;
        }
    }
    let w = write_pool(&st, &realm_id)?;
    if !game::set_group(w, account_id, b.group_id)
        .await
        .map_err(|_| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable"))?
    {
        return Err(ApiError::not_found());
    }
    audit(
        &st,
        &s,
        "admin.game_group_changed",
        &account_id.to_string(),
        Some(&realm_id),
        ip,
        json!({ "reason": why, "from": info.group_id, "to": b.group_id, "userid": info.userid }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
pub struct BanBody {
    /// Days; missing = permanent.
    days: Option<u32>,
    reason: String,
    /// Also disconnect the player now (needs OdinGuard's command queue on the realm).
    #[serde(default)]
    kick: bool,
}

#[derive(Serialize, ToSchema)]
pub struct BanResult {
    /// `true` if a kick was queued.
    kicked: bool,
}

pub(super) async fn game_target(
    st: &AppState,
    s: &Staff,
    realm_id: &str,
    account_id: u32,
) -> ApiResult<()> {
    let (cfg, pools) = realm(st, realm_id)?;
    let info = game::game_account(&pools.read, account_id)
        .await
        .map_err(|_| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable"))?
        .ok_or_else(ApiError::not_found)?;
    if info.group_id >= cfg.gm_group_min && !s.is_super() {
        return Err(ApiError::forbidden("rank_too_low"));
    }
    if let Some(owner) = staff::owner_of(&st.pg, realm_id, account_id as i32).await? {
        s.may_act_on(st, owner).await?;
    }
    Ok(())
}

pub(super) fn write_pool<'a>(st: &'a AppState, realm_id: &str) -> ApiResult<&'a sqlx::MySqlPool> {
    let (_, pools) = realm(st, realm_id)?;
    pools.write.as_ref().ok_or(ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "realm_read_only",
    ))
}

/// Bans a game account (permanent or for some days); optionally kicks it now.
#[utoipa::path(post, path = "/admin/realms/{realm}/game-accounts/{account_id}/ban", tag = "admin",
    params(("realm" = String, Path, description = "Realm id"), ("account_id" = u32, Path, description = "Game account id")),
    request_body = BanBody,
    responses((status = OK, body = BanResult, description = "Done"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission or rank (GM accounts need an administrator)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Reason missing or days out of range"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable or read-only")))]
pub async fn ban(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path((realm_id, account_id)): Path<(String, u32)>,
    Json(b): Json<BanBody>,
) -> ApiResult<Json<BanResult>> {
    s.need("game.ban")?;
    let why = reason(&b.reason)?;
    if b.days.is_some_and(|d| !(1..=3650).contains(&d)) {
        return Err(ApiError::bad("days_invalid"));
    }
    game_target(&st, &s, &realm_id, account_id).await?;
    let w = write_pool(&st, &realm_id)?;
    let until = b
        .days
        .map(|d| OffsetDateTime::now_utc().unix_timestamp() + i64::from(d) * 86_400);
    let unavailable = |_| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable");
    if !game::ban(w, account_id, until).await.map_err(unavailable)? {
        return Err(ApiError::not_found());
    }
    let kicked = b.kick && game::kick(w, account_id, &why, s.name()).await.is_ok();
    audit(
        &st,
        &s,
        "admin.game_banned",
        &account_id.to_string(),
        Some(&realm_id),
        ip,
        json!({ "reason": why, "days": b.days, "kicked": kicked }),
    )
    .await?;
    Ok(Json(BanResult { kicked }))
}

#[derive(Deserialize, ToSchema)]
pub struct ReasonBody {
    reason: String,
}

/// Lifts a game account ban.
#[utoipa::path(post, path = "/admin/realms/{realm}/game-accounts/{account_id}/unban", tag = "admin",
    params(("realm" = String, Path, description = "Realm id"), ("account_id" = u32, Path, description = "Game account id")),
    request_body = ReasonBody,
    responses((status = NO_CONTENT, description = "Done"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission or rank"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Reason missing"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable or read-only")))]
pub async fn unban(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path((realm_id, account_id)): Path<(String, u32)>,
    Json(b): Json<ReasonBody>,
) -> ApiResult<StatusCode> {
    s.need("game.ban")?;
    let why = reason(&b.reason)?;
    game_target(&st, &s, &realm_id, account_id).await?;
    let w = write_pool(&st, &realm_id)?;
    if !game::unban(w, account_id)
        .await
        .map_err(|_| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable"))?
    {
        return Err(ApiError::not_found());
    }
    audit(
        &st,
        &s,
        "admin.game_unbanned",
        &account_id.to_string(),
        Some(&realm_id),
        ip,
        json!({ "reason": why }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
