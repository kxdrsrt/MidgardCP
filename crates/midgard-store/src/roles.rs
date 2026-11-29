//! Roles and permissions (migration 0006).

use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

/// What an account may do: its permissions and its highest role rank (0 = no role).
#[derive(Debug, Clone, Default)]
pub struct Grants {
    pub permissions: Vec<String>,
    pub rank: i32,
    pub roles: Vec<String>,
}

impl Grants {
    pub fn has(&self, permission: &str) -> bool {
        self.permissions.iter().any(|p| p == "*" || p == permission)
    }

    pub fn is_staff(&self) -> bool {
        self.rank > 0
    }
}

pub async fn grants(pool: &PgPool, account: Uuid) -> Result<Grants, StoreError> {
    let rows: Vec<(String, i32, Option<String>)> = sqlx::query_as(
        "SELECT r.id, r.rank, p.permission FROM account_role ar JOIN role r ON r.id = ar.role_id \
         LEFT JOIN role_permission p ON p.role_id = r.id WHERE ar.account_id = $1",
    )
    .bind(account)
    .fetch_all(pool)
    .await?;
    let mut g = Grants::default();
    for (role, rank, perm) in rows {
        g.rank = g.rank.max(rank);
        if !g.roles.contains(&role) {
            g.roles.push(role);
        }
        if let Some(p) = perm
            && !g.permissions.contains(&p)
        {
            g.permissions.push(p);
        }
    }
    g.roles.sort();
    Ok(g)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Role {
    pub id: String,
    pub name: String,
    pub rank: i32,
}

pub async fn list(pool: &PgPool) -> Result<Vec<Role>, StoreError> {
    Ok(
        sqlx::query_as("SELECT id, name, rank FROM role ORDER BY rank DESC, id")
            .fetch_all(pool)
            .await?,
    )
}

/// Replaces the account's roles (rights are read per request, so they apply at once) and keeps `is_admin` in step.
pub async fn set_roles(
    pool: &PgPool,
    account: Uuid,
    roles: &[String],
    by: Uuid,
) -> Result<(), StoreError> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM account_role WHERE account_id = $1")
        .bind(account)
        .execute(&mut *tx)
        .await?;
    for r in roles {
        sqlx::query(
            "INSERT INTO account_role (account_id, role_id, granted_by) VALUES ($1, $2, $3)",
        )
        .bind(account)
        .bind(r)
        .bind(by)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("UPDATE account SET is_admin = EXISTS (SELECT 1 FROM account_role WHERE account_id = $1 AND role_id = 'admin') WHERE id = $1")
        .bind(account)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Every permission a role can hold (`*` is reserved for the built-in `admin` role).
pub const PERMISSIONS: &[&str] = &[
    "admin.dashboard",
    "accounts.view",
    "accounts.lock",
    "accounts.delete",
    "roles.manage",
    "game.ban",
    "game.groups",
    "ip.ban",
    "news.manage",
    "pages.manage",
    "site.manage",
    "logs.view",
    "logs.chat",
    "inbox.grant",
    "tickets.manage",
    "shop.manage",
    "donations.manage",
    "api_keys.manage",
];

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RoleDetail {
    pub id: String,
    pub name: String,
    pub rank: i32,
    pub builtin: bool,
    pub permissions: Vec<String>,
    pub members: i64,
}

pub async fn detailed(pool: &PgPool) -> Result<Vec<RoleDetail>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT r.id, r.name, r.rank, r.builtin, \
                COALESCE(array_agg(p.permission ORDER BY p.permission) FILTER (WHERE p.permission IS NOT NULL), '{}') AS permissions, \
                (SELECT count(*) FROM account_role ar WHERE ar.role_id = r.id) AS members \
         FROM role r LEFT JOIN role_permission p ON p.role_id = r.id \
         GROUP BY r.id ORDER BY r.rank DESC, r.id",
    )
    .fetch_all(pool)
    .await?)
}

/// Creates (`create`) or updates a role with exactly these permissions; `false` if the id is taken (create) or
/// unknown (update). Permissions apply at once, because grants are read per request.
pub async fn save(
    pool: &PgPool,
    id: &str,
    name: &str,
    rank: i32,
    permissions: &[String],
    create: bool,
) -> Result<bool, StoreError> {
    let mut tx = pool.begin().await?;
    let q = if create {
        "INSERT INTO role (id, name, rank) VALUES ($1, $2, $3) ON CONFLICT (id) DO NOTHING"
    } else {
        "UPDATE role SET name = $2, rank = $3 WHERE id = $1"
    };
    if sqlx::query(q)
        .bind(id)
        .bind(name)
        .bind(rank)
        .execute(&mut *tx)
        .await?
        .rows_affected()
        == 0
    {
        return Ok(false);
    }
    sqlx::query("DELETE FROM role_permission WHERE role_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for p in permissions {
        sqlx::query("INSERT INTO role_permission (role_id, permission) VALUES ($1, $2)")
            .bind(id)
            .bind(p)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// Deletes a custom role nobody holds; `false` if it is built in, held or unknown.
pub async fn delete(pool: &PgPool, id: &str) -> Result<bool, StoreError> {
    Ok(sqlx::query(
        "DELETE FROM role WHERE id = $1 AND NOT builtin \
         AND NOT EXISTS (SELECT 1 FROM account_role WHERE role_id = $1)",
    )
    .bind(id)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}
