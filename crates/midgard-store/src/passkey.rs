//! Passkeys and their one-time WebAuthn challenges (migration 0027).

use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::StoreError;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Passkey {
    pub id: Uuid,
    pub account_id: Uuid,
    pub credential_id: Vec<u8>,
    pub public_key: Vec<u8>,
    pub sign_count: i64,
    pub name: String,
    pub backed_up: bool,
    pub created_at: OffsetDateTime,
    pub last_used_at: Option<OffsetDateTime>,
}

const COLS: &str = "id, account_id, credential_id, public_key, sign_count, name, backed_up, created_at, last_used_at";

pub struct NewPasskey<'a> {
    pub account_id: Uuid,
    pub credential_id: &'a [u8],
    pub public_key: &'a [u8],
    pub alg: i64,
    pub sign_count: u32,
    pub name: &'a str,
    pub aaguid: Uuid,
    pub backup_eligible: bool,
    pub backed_up: bool,
}

/// A challenge valid for `minutes`; old ones are cleared on the way.
pub async fn challenge(
    pool: &PgPool,
    purpose: &str,
    account: Option<Uuid>,
    challenge: &[u8],
    minutes: i32,
) -> Result<Uuid, StoreError> {
    sqlx::query("DELETE FROM webauthn_challenge WHERE expires_at < now()")
        .execute(pool)
        .await?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO webauthn_challenge (id, challenge, purpose, account_id, expires_at) \
         VALUES ($1, $2, $3, $4, now() + make_interval(mins => $5))",
    )
    .bind(id)
    .bind(challenge)
    .bind(purpose)
    .bind(account)
    .bind(minutes)
    .execute(pool)
    .await?;
    Ok(id)
}

/// Takes a challenge (once): its bytes and account, if it exists, fits the purpose and has not expired.
pub async fn take_challenge(
    pool: &PgPool,
    id: Uuid,
    purpose: &str,
) -> Result<Option<(Vec<u8>, Option<Uuid>)>, StoreError> {
    Ok(sqlx::query_as(
        "DELETE FROM webauthn_challenge WHERE id = $1 AND purpose = $2 AND expires_at > now() \
         RETURNING challenge, account_id",
    )
    .bind(id)
    .bind(purpose)
    .fetch_optional(pool)
    .await?)
}

/// `None` if this credential is registered already (to anyone).
pub async fn create(pool: &PgPool, p: &NewPasskey<'_>) -> Result<Option<Uuid>, StoreError> {
    let id = Uuid::now_v7();
    let r = sqlx::query(
        "INSERT INTO passkey (id, account_id, credential_id, public_key, alg, sign_count, name, aaguid, \
         backup_eligible, backed_up) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
         ON CONFLICT (credential_id) DO NOTHING",
    )
    .bind(id)
    .bind(p.account_id)
    .bind(p.credential_id)
    .bind(p.public_key)
    .bind(p.alg as i32)
    .bind(i64::from(p.sign_count))
    .bind(p.name)
    .bind(p.aaguid)
    .bind(p.backup_eligible)
    .bind(p.backed_up)
    .execute(pool)
    .await?;
    Ok((r.rows_affected() == 1).then_some(id))
}

pub async fn by_credential(
    pool: &PgPool,
    credential_id: &[u8],
) -> Result<Option<Passkey>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM passkey WHERE credential_id = $1"
    )))
    .bind(credential_id)
    .fetch_optional(pool)
    .await?)
}

pub async fn list(pool: &PgPool, account: Uuid) -> Result<Vec<Passkey>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM passkey WHERE account_id = $1 ORDER BY created_at"
    )))
    .bind(account)
    .fetch_all(pool)
    .await?)
}

/// Records a sign-in. `false` if the signature counter did not move forward: both zero (passkeys that do not count)
/// is fine, anything else must grow, or the credential may have been copied.
pub async fn used(
    pool: &PgPool,
    id: Uuid,
    sign_count: u32,
    backed_up: bool,
) -> Result<bool, StoreError> {
    Ok(sqlx::query(
        "UPDATE passkey SET sign_count = $2, backed_up = $3, last_used_at = now() \
         WHERE id = $1 AND (($2 = 0 AND sign_count = 0) OR $2 > sign_count)",
    )
    .bind(id)
    .bind(i64::from(sign_count))
    .bind(backed_up)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn delete(pool: &PgPool, account: Uuid, id: Uuid) -> Result<bool, StoreError> {
    Ok(
        sqlx::query("DELETE FROM passkey WHERE id = $1 AND account_id = $2")
            .bind(id)
            .bind(account)
            .execute(pool)
            .await?
            .rows_affected()
            == 1,
    )
}
