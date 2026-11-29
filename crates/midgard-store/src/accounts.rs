//! Web (master) accounts and their sessions, second factor, e-mail tokens and game account links.

use blake2::{Blake2b, Digest, digest::consts::U32};
use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

pub fn token_hash(token: &str) -> Vec<u8> {
    Blake2b::<U32>::digest(token.as_bytes()).to_vec()
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Account {
    pub id: Uuid,
    pub email: String,
    pub email_verified: bool,
    pub password_hash: Option<String>,
    pub display_name: String,
    /// The master account's login name (also the name of its game accounts); `None` for older accounts.
    pub username: Option<String>,
    pub locale: String,
    /// Realm id the pages show first; `None`: the first realm.
    pub preferred_realm: Option<String>,
    pub is_admin: bool,
    pub status: String,
    pub auth_epoch: i32,
    pub has_totp: bool,
    /// Has at least one role (staff must use 2FA).
    pub is_staff: bool,
    /// File name of the profile picture (`assets/avatar/<name>`), if there is one.
    pub avatar: Option<String>,
    /// Number of the master account: its game accounts have the ids of block `master_no` (see `midgard_core::ids`).
    pub master_no: i64,
}

const ACCOUNT_COLS: &str = "a.id, a.email::text AS email, a.email_verified_at IS NOT NULL AS email_verified, \
    a.password_hash, a.display_name, a.username::text AS username, a.locale, a.preferred_realm, a.is_admin, a.status, a.auth_epoch, \
    EXISTS (SELECT 1 FROM account_totp t WHERE t.account_id = a.id AND t.confirmed_at IS NOT NULL) AS has_totp, \
    EXISTS (SELECT 1 FROM account_role r WHERE r.account_id = a.id) AS is_staff, a.avatar, a.master_no";

pub async fn by_email(pool: &PgPool, email: &str) -> Result<Option<Account>, StoreError> {
    let sql = format!("SELECT {ACCOUNT_COLS} FROM account a WHERE a.email = $1");
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(email)
        .fetch_optional(pool)
        .await?)
}

/// Looks an account up by what a person types to sign in: the e-mail address (contains `@`) or the user name.
pub async fn by_login(pool: &PgPool, identifier: &str) -> Result<Option<Account>, StoreError> {
    let sql = if identifier.contains('@') {
        format!("SELECT {ACCOUNT_COLS} FROM account a WHERE a.email = $1")
    } else {
        format!("SELECT {ACCOUNT_COLS} FROM account a WHERE a.username = $1::citext")
    };
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(identifier)
        .fetch_optional(pool)
        .await?)
}

/// `true` if a master account has this user name (case-insensitive).
pub async fn username_taken(pool: &PgPool, username: &str) -> Result<bool, StoreError> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM account WHERE username = $1::citext)")
            .bind(username)
            .fetch_one(pool)
            .await?,
    )
}

/// Result of [`create_master`].
#[derive(Debug, PartialEq, Eq)]
pub enum CreateMaster {
    Created(Uuid),
    EmailTaken,
    UsernameTaken,
}

/// A master account: login name and password, e-mail address unconfirmed (`verified = false`: a link is mailed) or
/// confirmed already. `secret` is the sealed data for the game accounts that are made once the address is confirmed.
pub async fn create_master(
    pool: &PgPool,
    email: &str,
    username: &str,
    password_hash: &str,
    locale: &str,
    secret: Option<&[u8]>,
    verified: bool,
) -> Result<CreateMaster, StoreError> {
    let id = Uuid::now_v7();
    let res = sqlx::query(
        "INSERT INTO account (id, email, display_name, username, password_hash, locale, signup_secret, email_verified_at) \
         VALUES ($1, $2, $3, $3, $4, $5, $6, CASE WHEN $7 THEN now() END) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(email)
    .bind(username)
    .bind(password_hash)
    .bind(locale)
    .bind(secret)
    .bind(verified)
    .execute(pool)
    .await?;
    if res.rows_affected() == 1 {
        return Ok(CreateMaster::Created(id));
    }
    // A conflict on the address or on the name: tell which (the name is public anyway).
    Ok(if username_taken(pool, username).await? {
        CreateMaster::UsernameTaken
    } else {
        CreateMaster::EmailTaken
    })
}

/// The sealed game-account data of sign-ups still waiting for their address to be confirmed (at most 5000, the
/// hourly purge keeps this short).
pub async fn pending_signup_secrets(pool: &PgPool) -> Result<Vec<Vec<u8>>, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT signup_secret FROM account WHERE signup_secret IS NOT NULL AND email_verified_at IS NULL \
         AND status = 'active' LIMIT 5000",
    )
    .fetch_all(pool)
    .await?)
}

/// Form sign-ups (they have a password, no linked sign-in, game account, role or booking) whose address is still
/// unconfirmed after `days`: with the avatar file name to remove.
pub async fn stale_unverified(
    pool: &PgPool,
    days: i32,
) -> Result<Vec<(Uuid, Option<String>)>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT a.id, a.avatar FROM account a \
         WHERE a.status = 'active' AND a.email_verified_at IS NULL AND a.password_hash IS NOT NULL \
           AND a.created_at < now() - make_interval(days => $1) \
           AND NOT EXISTS (SELECT 1 FROM account_identity i WHERE i.account_id = a.id) \
           AND NOT EXISTS (SELECT 1 FROM game_account_link l WHERE l.account_id = a.id) \
           AND NOT EXISTS (SELECT 1 FROM account_role r WHERE r.account_id = a.id) \
           AND NOT EXISTS (SELECT 1 FROM ledger_entry e WHERE e.account_id = a.id) \
           AND NOT EXISTS (SELECT 1 FROM escrow_item x WHERE x.account_id = a.id) \
         ORDER BY a.created_at LIMIT 200",
    )
    .bind(days)
    .fetch_all(pool)
    .await?)
}

/// The account whose id ends in these 12 hex digits (the sign-in handle of `midgard-server::sso::handle`).
pub async fn by_handle_hex(pool: &PgPool, hex12: &str) -> Result<Option<Account>, StoreError> {
    let sql = format!(
        "SELECT {ACCOUNT_COLS} FROM account a WHERE right(a.id::text, 12) = $1 ORDER BY a.created_at LIMIT 1"
    );
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(hex12)
        .fetch_optional(pool)
        .await?)
}

/// Sets (or, with `None`, removes) the profile picture; returns the file name it replaces.
pub async fn set_avatar(
    pool: &PgPool,
    id: Uuid,
    file: Option<&str>,
) -> Result<Option<String>, StoreError> {
    Ok(sqlx::query_scalar(
        "WITH old AS (SELECT avatar FROM account WHERE id = $1 FOR UPDATE) \
         UPDATE account SET avatar = $2 FROM old WHERE account.id = $1 RETURNING old.avatar",
    )
    .bind(id)
    .bind(file)
    .fetch_optional(pool)
    .await?
    .flatten())
}

/// Takes the sealed game-account data of an account (once); `None` if there is none.
pub async fn take_signup_secret(pool: &PgPool, id: Uuid) -> Result<Option<Vec<u8>>, StoreError> {
    let mut tx = pool.begin().await?;
    let secret: Option<Option<Vec<u8>>> =
        sqlx::query_scalar("SELECT signup_secret FROM account WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let secret = secret.flatten();
    if secret.is_some() {
        sqlx::query("UPDATE account SET signup_secret = NULL WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(secret)
}

/// Puts the sealed game-account data back after a realm could not be reached, so a later pass can finish the job
/// (only if nothing else was stored meanwhile).
pub async fn keep_signup_secret(pool: &PgPool, id: Uuid, secret: &[u8]) -> Result<(), StoreError> {
    sqlx::query("UPDATE account SET signup_secret = $2 WHERE id = $1 AND signup_secret IS NULL")
        .bind(id)
        .bind(secret)
        .execute(pool)
        .await?;
    Ok(())
}

/// Accounts with a confirmed address whose game accounts still wait (a realm was not reachable): the ones younger
/// than `days` to try again, and how many older ones were given up (their sealed data is deleted).
pub async fn waiting_for_game_accounts(
    pool: &PgPool,
    days: i32,
) -> Result<(Vec<Uuid>, u64), StoreError> {
    let gave_up = sqlx::query(
        "UPDATE account SET signup_secret = NULL \
         WHERE signup_secret IS NOT NULL AND email_verified_at IS NOT NULL \
           AND created_at < now() - make_interval(days => $1)",
    )
    .bind(days)
    .execute(pool)
    .await?
    .rows_affected();
    let ids = sqlx::query_scalar(
        "SELECT id FROM account WHERE signup_secret IS NOT NULL AND email_verified_at IS NOT NULL \
         ORDER BY created_at LIMIT 100",
    )
    .fetch_all(pool)
    .await?;
    Ok((ids, gave_up))
}

pub async fn by_id(pool: &PgPool, id: Uuid) -> Result<Option<Account>, StoreError> {
    let sql = format!("SELECT {ACCOUNT_COLS} FROM account a WHERE a.id = $1");
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

pub async fn set_preferred_realm(
    pool: &PgPool,
    id: Uuid,
    realm: Option<&str>,
) -> Result<(), StoreError> {
    sqlx::query("UPDATE account SET preferred_realm = $2 WHERE id = $1")
        .bind(id)
        .bind(realm)
        .execute(pool)
        .await?;
    Ok(())
}

/// `None` if the e-mail address is taken.
pub async fn create(
    pool: &PgPool,
    email: &str,
    display_name: &str,
    password_hash: &str,
    locale: &str,
) -> Result<Option<Uuid>, StoreError> {
    let id = Uuid::now_v7();
    let res = sqlx::query(
        "INSERT INTO account (id, email, display_name, password_hash, locale) VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (email) DO NOTHING",
    )
    .bind(id)
    .bind(email)
    .bind(display_name)
    .bind(password_hash)
    .bind(locale)
    .execute(pool)
    .await?;
    Ok((res.rows_affected() == 1).then_some(id))
}

/// An account without a password whose address is confirmed (made by an e-mail link or code). `None` if the address
/// has an account already.
pub async fn create_passwordless(
    pool: &PgPool,
    email: &str,
    display_name: &str,
    locale: &str,
) -> Result<Option<Uuid>, StoreError> {
    let id = Uuid::now_v7();
    let res = sqlx::query(
        "INSERT INTO account (id, email, display_name, locale, email_verified_at) VALUES ($1, $2, $3, $4, now()) \
         ON CONFLICT (email) DO NOTHING",
    )
    .bind(id)
    .bind(email)
    .bind(display_name)
    .bind(locale)
    .execute(pool)
    .await?;
    Ok((res.rows_affected() == 1).then_some(id))
}

/// Raises the auth epoch (every session made before is invalid at once) and deletes those session rows.
const END_ALL_SESSIONS: &str = "WITH a AS (UPDATE account SET auth_epoch = auth_epoch + 1 WHERE id = $1 RETURNING id) \
     DELETE FROM session WHERE account_id IN (SELECT id FROM a)";

/// New password; raises the auth epoch so every existing session ends.
pub async fn set_password(pool: &PgPool, id: Uuid, password_hash: &str) -> Result<(), StoreError> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE account SET password_hash = $2 WHERE id = $1")
        .bind(id)
        .bind(password_hash)
        .execute(&mut *tx)
        .await?;
    sqlx::query(END_ALL_SESSIONS)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Ends every session of the account (the auth epoch no longer matches).
pub async fn bump_epoch(pool: &PgPool, id: Uuid) -> Result<(), StoreError> {
    sqlx::query(END_ALL_SESSIONS).bind(id).execute(pool).await?;
    Ok(())
}

/// Removes every sign-in way besides the password (passkeys, linked providers, 2FA) from an account whose address was
/// never confirmed: whoever registered it may not be the owner of the address who now claims it by a reset.
pub async fn forget_unclaimed_sign_ins(pool: &PgPool, id: Uuid) -> Result<(), StoreError> {
    let mut tx = pool.begin().await?;
    for q in [
        "DELETE FROM passkey WHERE account_id = $1",
        "DELETE FROM account_identity WHERE account_id = $1",
        "DELETE FROM account_totp WHERE account_id = $1",
    ] {
        sqlx::query(q).bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn mark_email_verified(pool: &PgPool, id: Uuid) -> Result<(), StoreError> {
    sqlx::query(
        "UPDATE account SET email_verified_at = COALESCE(email_verified_at, now()) WHERE id = $1",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

// --- sessions ---

#[derive(Debug, Clone)]
pub struct NewSession {
    pub token: String,
    pub csrf_token: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SessionRow {
    pub id: Uuid,
    pub account_id: Uuid,
    pub csrf_token: String,
    pub mfa_passed: bool,
    pub reauth_fresh: bool,
}

/// A session waiting for the second factor is not "freshly confirmed" (`reauth_at` stays empty until [`pass_mfa`]).
pub async fn create_session(
    pool: &PgPool,
    account: &Account,
    mfa_passed: bool,
    lifetime_days: u32,
    ip: Option<std::net::IpAddr>,
    user_agent: Option<&str>,
) -> Result<NewSession, StoreError> {
    let s = NewSession {
        token: midgard_core::secret::random_token(),
        csrf_token: midgard_core::secret::random_token(),
    };
    sqlx::query(
        "INSERT INTO session (id, token_hash, account_id, auth_epoch, csrf_token, mfa_passed, reauth_at, expires_at, ip, user_agent) \
         VALUES ($1, $2, $3, $4, $5, $6, CASE WHEN $6 THEN now() END, now() + make_interval(days => $7), $8::inet, $9)",
    )
    .bind(Uuid::now_v7())
    .bind(token_hash(&s.token))
    .bind(account.id)
    .bind(account.auth_epoch)
    .bind(&s.csrf_token)
    .bind(mfa_passed)
    .bind(lifetime_days as i32)
    .bind(ip.map(|i| i.to_string()))
    .bind(user_agent.map(|u| &u[..u.len().min(300)]))
    .execute(pool)
    .await?;
    Ok(s)
}

/// A valid session: not expired, not idle too long, account active and the auth epoch unchanged.
/// Refreshes `last_seen_at`.
pub async fn session(
    pool: &PgPool,
    token: &str,
    idle_days: u32,
) -> Result<Option<SessionRow>, StoreError> {
    Ok(sqlx::query_as(
        "UPDATE session s SET last_seen_at = now() FROM account a \
         WHERE s.token_hash = $1 AND a.id = s.account_id AND a.status = 'active' AND a.auth_epoch = s.auth_epoch \
         AND s.expires_at > now() AND s.last_seen_at > now() - make_interval(days => $2) \
         RETURNING s.id, s.account_id, s.csrf_token, s.mfa_passed, \
         (s.reauth_at IS NOT NULL AND s.reauth_at > now() - interval '10 minutes') AS reauth_fresh",
    )
    .bind(token_hash(token))
    .bind(idle_days as i32)
    .fetch_optional(pool)
    .await?)
}

pub async fn pass_mfa(pool: &PgPool, session_id: Uuid) -> Result<(), StoreError> {
    sqlx::query("UPDATE session SET mfa_passed = true, reauth_at = now() WHERE id = $1")
        .bind(session_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn mark_reauth(pool: &PgPool, session_id: Uuid) -> Result<(), StoreError> {
    sqlx::query("UPDATE session SET reauth_at = now() WHERE id = $1")
        .bind(session_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete_session(pool: &PgPool, token: &str) -> Result<(), StoreError> {
    sqlx::query("DELETE FROM session WHERE token_hash = $1")
        .bind(token_hash(token))
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete_session_id(pool: &PgPool, id: Uuid) -> Result<(), StoreError> {
    sqlx::query("DELETE FROM session WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Ends every session of the account except `keep` (raise the epoch for a hard cut instead).
pub async fn delete_other_sessions(
    pool: &PgPool,
    account_id: Uuid,
    keep: Uuid,
) -> Result<u64, StoreError> {
    Ok(
        sqlx::query("DELETE FROM session WHERE account_id = $1 AND id <> $2")
            .bind(account_id)
            .bind(keep)
            .execute(pool)
            .await?
            .rows_affected(),
    )
}

// --- second factor ---

pub async fn totp_begin(
    pool: &PgPool,
    account_id: Uuid,
    secret_enc: &[u8],
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO account_totp (account_id, secret_enc) VALUES ($1, $2) \
         ON CONFLICT (account_id) DO UPDATE SET secret_enc = EXCLUDED.secret_enc, last_step = 0, recovery_hashes = '{}' \
         WHERE account_totp.confirmed_at IS NULL",
    )
    .bind(account_id)
    .bind(secret_enc)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TotpRow {
    pub secret_enc: Vec<u8>,
    pub confirmed: bool,
    pub last_step: i64,
    pub recovery_hashes: Vec<String>,
}

pub async fn totp(pool: &PgPool, account_id: Uuid) -> Result<Option<TotpRow>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT secret_enc, confirmed_at IS NOT NULL AS confirmed, last_step, recovery_hashes FROM account_totp WHERE account_id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?)
}

/// Stores a used step; `false` if it was used before (conditional update: no replay, also under concurrency).
pub async fn totp_use_step(pool: &PgPool, account_id: Uuid, step: i64) -> Result<bool, StoreError> {
    Ok(sqlx::query(
        "UPDATE account_totp SET last_step = $2 WHERE account_id = $1 AND last_step < $2",
    )
    .bind(account_id)
    .bind(step)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn totp_confirm(
    pool: &PgPool,
    account_id: Uuid,
    recovery_hashes: &[String],
) -> Result<(), StoreError> {
    sqlx::query(
        "UPDATE account_totp SET confirmed_at = now(), recovery_hashes = $2 WHERE account_id = $1",
    )
    .bind(account_id)
    .bind(recovery_hashes)
    .execute(pool)
    .await?;
    Ok(())
}

/// Consumes a recovery code hash (exact match); `false` if it is not there.
pub async fn totp_use_recovery(
    pool: &PgPool,
    account_id: Uuid,
    hash: &str,
) -> Result<bool, StoreError> {
    Ok(sqlx::query(
        "UPDATE account_totp SET recovery_hashes = array_remove(recovery_hashes, $2) \
         WHERE account_id = $1 AND $2 = ANY(recovery_hashes)",
    )
    .bind(account_id)
    .bind(hash)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// Removes the second factor and ends all sessions.
pub async fn totp_remove(pool: &PgPool, account_id: Uuid) -> Result<(), StoreError> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM account_totp WHERE account_id = $1")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(END_ALL_SESSIONS)
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

// --- e-mail tokens ---

pub async fn email_token(
    pool: &PgPool,
    account_id: Uuid,
    purpose: &str,
    hours: i32,
) -> Result<String, StoreError> {
    let token = midgard_core::secret::random_token();
    sqlx::query(
        "INSERT INTO email_token (token_hash, account_id, purpose, expires_at) VALUES ($1, $2, $3, now() + make_interval(hours => $4))",
    )
    .bind(token_hash(&token))
    .bind(account_id)
    .bind(purpose)
    .bind(hours)
    .execute(pool)
    .await?;
    Ok(token)
}

/// Uses a token once; returns its account.
pub async fn use_email_token(
    pool: &PgPool,
    token: &str,
    purpose: &str,
) -> Result<Option<Uuid>, StoreError> {
    Ok(sqlx::query_scalar(
        "UPDATE email_token SET used_at = now() WHERE token_hash = $1 AND purpose = $2 AND used_at IS NULL AND expires_at > now() \
         RETURNING account_id",
    )
    .bind(token_hash(token))
    .bind(purpose)
    .fetch_optional(pool)
    .await?)
}

// --- game account links ---

#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct Link {
    pub realm_id: String,
    pub game_account_id: i32,
    pub userid: String,
    pub created_by_cp: bool,
}

/// Links of an account in every realm.
pub async fn all_links(pool: &PgPool, account_id: Uuid) -> Result<Vec<Link>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT realm_id, game_account_id, userid, created_by_cp FROM game_account_link \
         WHERE account_id = $1 ORDER BY realm_id, linked_at",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?)
}

pub async fn links(
    pool: &PgPool,
    account_id: Uuid,
    realm_id: &str,
) -> Result<Vec<Link>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT realm_id, game_account_id, userid, created_by_cp FROM game_account_link \
         WHERE account_id = $1 AND realm_id = $2 ORDER BY linked_at",
    )
    .bind(account_id)
    .bind(realm_id)
    .fetch_all(pool)
    .await?)
}

/// `false` if the game account is linked to a web account already.
pub async fn add_link(
    pool: &PgPool,
    account_id: Uuid,
    realm_id: &str,
    game_account_id: i32,
    userid: &str,
    created_by_cp: bool,
) -> Result<bool, StoreError> {
    Ok(sqlx::query(
        "INSERT INTO game_account_link (account_id, realm_id, game_account_id, userid, created_by_cp) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (realm_id, game_account_id) DO NOTHING",
    )
    .bind(account_id)
    .bind(realm_id)
    .bind(game_account_id)
    .bind(userid)
    .bind(created_by_cp)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// `true` if the game account belongs to a web account (any).
pub async fn game_account_linked(
    pool: &PgPool,
    realm_id: &str,
    game_account_id: i32,
) -> Result<bool, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM game_account_link WHERE realm_id = $1 AND game_account_id = $2)",
    )
    .bind(realm_id)
    .bind(game_account_id)
    .fetch_one(pool)
    .await?)
}

pub async fn owns_game_account(
    pool: &PgPool,
    account_id: Uuid,
    realm_id: &str,
    game_account_id: i32,
) -> Result<bool, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM game_account_link WHERE account_id = $1 AND realm_id = $2 AND game_account_id = $3)",
    )
    .bind(account_id)
    .bind(realm_id)
    .bind(game_account_id)
    .fetch_one(pool)
    .await?)
}

// --- audit ---

pub async fn audit(
    pool: &PgPool,
    actor: Option<Uuid>,
    action: &str,
    target: Option<&str>,
    realm: Option<&str>,
    ip: Option<std::net::IpAddr>,
    details: serde_json::Value,
) -> Result<(), StoreError> {
    sqlx::query("INSERT INTO audit_log (actor_id, action, target, realm_id, ip, details) VALUES ($1, $2, $3, $4, $5::inet, $6)")
        .bind(actor)
        .bind(action)
        .bind(target)
        .bind(realm)
        .bind(ip.map(|i| i.to_string()))
        .bind(details)
        .execute(pool)
        .await?;
    Ok(())
}

/// Records a second-factor attempt; returns its id and the attempts of the last 24 h including this one.
pub async fn mfa_attempt(pool: &PgPool, account: Uuid) -> Result<(i64, i64), StoreError> {
    let id: i64 =
        sqlx::query_scalar("INSERT INTO mfa_attempt (account_id) VALUES ($1) RETURNING id")
            .bind(account)
            .fetch_one(pool)
            .await?;
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mfa_attempt WHERE account_id = $1 AND at > now() - interval '24 hours'",
    )
    .bind(account)
    .fetch_one(pool)
    .await?;
    sqlx::query("DELETE FROM mfa_attempt WHERE at < now() - interval '24 hours'")
        .execute(pool)
        .await?;
    Ok((id, n))
}

/// A right code: its attempt does not count.
pub async fn mfa_attempt_ok(pool: &PgPool, id: i64) -> Result<(), StoreError> {
    sqlx::query("DELETE FROM mfa_attempt WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}
