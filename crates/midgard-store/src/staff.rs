//! Queries for the staff pages: account search, account history, dashboard numbers.

use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::StoreError;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AccountRow {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
    pub status: String,
    pub email_verified: bool,
    pub has_totp: bool,
    pub created_at: OffsetDateTime,
    pub roles: Vec<String>,
    /// `realm:userid` of linked game accounts.
    pub game_accounts: Vec<String>,
}

const ROW: &str = "a.id, a.email::text AS email, a.display_name, a.status, a.email_verified_at IS NOT NULL AS email_verified, \
    EXISTS (SELECT 1 FROM account_totp t WHERE t.account_id = a.id AND t.confirmed_at IS NOT NULL) AS has_totp, \
    a.created_at, \
    COALESCE((SELECT array_agg(role_id ORDER BY role_id) FROM account_role r WHERE r.account_id = a.id), '{}') AS roles, \
    COALESCE((SELECT array_agg(l.realm_id || ':' || l.userid ORDER BY l.realm_id, l.userid) \
              FROM game_account_link l WHERE l.account_id = a.id), '{}') AS game_accounts";

/// Web accounts whose e-mail, name or linked game user id contains `q` (case-insensitive), newest first.
/// `game_id` is a typed game account id: it finds the accounts linked to that id. Only when no link has it, `master_no`
/// (the number the id leads to by `midgard_core::ids::master_of`, or a typed `#12`) is used, because an id outside
/// its block (taken when a reserved one was in use) would name the wrong master account.
pub async fn search(
    pool: &PgPool,
    q: &str,
    limit: i64,
    master_no: Option<i64>,
    game_id: Option<i32>,
) -> Result<Vec<AccountRow>, StoreError> {
    let pattern = format!(
        "%{}%",
        q.trim()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let sql = format!(
        "SELECT {ROW} FROM account a WHERE $1 = '%%' OR a.email::text ILIKE $1 OR a.display_name ILIKE $1 \
         OR EXISTS (SELECT 1 FROM game_account_link l WHERE l.account_id = a.id AND l.userid ILIKE $1) \
         OR EXISTS (SELECT 1 FROM game_account_link l WHERE l.account_id = a.id AND l.game_account_id = $4) \
         OR (a.master_no = $3 AND NOT EXISTS (SELECT 1 FROM game_account_link l WHERE l.game_account_id = $4)) \
         ORDER BY a.created_at DESC LIMIT $2"
    );
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(pattern)
        .bind(limit)
        .bind(master_no)
        .bind(game_id)
        .fetch_all(pool)
        .await?)
}

pub async fn account(pool: &PgPool, id: Uuid) -> Result<Option<AccountRow>, StoreError> {
    let sql = format!("SELECT {ROW} FROM account a WHERE a.id = $1");
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

/// Highest role rank of an account (0 = no role).
pub async fn rank(pool: &PgPool, id: Uuid) -> Result<i32, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT COALESCE(max(r.rank), 0) FROM account_role ar JOIN role r ON r.id = ar.role_id WHERE ar.account_id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await?)
}

/// `active` or `locked`; locking ends every session of the account.
pub async fn set_status(pool: &PgPool, id: Uuid, locked: bool) -> Result<(), StoreError> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE account SET status = $2, auth_epoch = auth_epoch + CASE WHEN $2 = 'locked' THEN 1 ELSE 0 END \
         WHERE id = $1 AND status <> 'deleted'",
    )
    .bind(id)
    .bind(if locked { "locked" } else { "active" })
    .execute(&mut *tx)
    .await?;
    if locked {
        sqlx::query("DELETE FROM session WHERE account_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Web account that owns a game account, if any.
pub async fn owner_of(
    pool: &PgPool,
    realm: &str,
    game_account: i32,
) -> Result<Option<Uuid>, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT account_id FROM game_account_link WHERE realm_id = $1 AND game_account_id = $2",
    )
    .bind(realm)
    .bind(game_account)
    .fetch_optional(pool)
    .await?)
}

/// Active accounts holding a role.
pub async fn holders(pool: &PgPool, role: &str) -> Result<i64, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM account_role ar JOIN account a ON a.id = ar.account_id \
         WHERE ar.role_id = $1 AND a.status = 'active'",
    )
    .bind(role)
    .fetch_one(pool)
    .await?)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AuditRow {
    pub at: OffsetDateTime,
    pub actor: Option<String>,
    pub action: String,
    pub target: Option<String>,
    pub realm_id: Option<String>,
    pub ip: Option<String>,
    pub details: serde_json::Value,
}

const AUDIT: &str = "SELECT l.at, a.email::text AS actor, l.action, l.target, l.realm_id, host(l.ip) AS ip, l.details \
     FROM audit_log l LEFT JOIN account a ON a.id = l.actor_id";

/// Entries by or about the account, newest first.
pub async fn audit_for(pool: &PgPool, id: Uuid, limit: i64) -> Result<Vec<AuditRow>, StoreError> {
    let sql = format!("{AUDIT} WHERE l.actor_id = $1 OR l.target = $2 ORDER BY l.at DESC LIMIT $3");
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .bind(id.to_string())
        .bind(limit)
        .fetch_all(pool)
        .await?)
}

/// Staff actions (everything that is not a player's own sign-in), newest first.
pub async fn recent_staff_actions(pool: &PgPool, limit: i64) -> Result<Vec<AuditRow>, StoreError> {
    let sql = format!(
        "{AUDIT} WHERE l.action LIKE 'admin.%' OR l.action LIKE 'setup.%' ORDER BY l.at DESC LIMIT $1"
    );
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(limit)
        .fetch_all(pool)
        .await?)
}

#[derive(Debug, Clone, Default, sqlx::FromRow)]
pub struct Counts {
    pub accounts: i64,
    pub registered_24h: i64,
    pub registered_7d: i64,
    pub locked: i64,
    pub game_accounts: i64,
    pub failed_logins_24h: i64,
}

pub async fn counts(pool: &PgPool) -> Result<Counts, StoreError> {
    Ok(sqlx::query_as(
        "SELECT (SELECT count(*) FROM account WHERE status <> 'deleted') AS accounts, \
                (SELECT count(*) FROM account WHERE created_at > now() - interval '24 hours') AS registered_24h, \
                (SELECT count(*) FROM account WHERE created_at > now() - interval '7 days') AS registered_7d, \
                (SELECT count(*) FROM account WHERE status = 'locked') AS locked, \
                (SELECT count(*) FROM game_account_link) AS game_accounts, \
                (SELECT count(*) FROM audit_log WHERE action = 'auth.login_failed' AND at > now() - interval '24 hours') \
                    AS failed_logins_24h",
    )
    .fetch_one(pool)
    .await?)
}
