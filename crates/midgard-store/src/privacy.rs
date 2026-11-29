//! Data protection (GDPR art. 15, 17, 20): an export of everything MidgardCP keeps about a web account, and its
//! deletion. Deleting removes or blanks personal data; rows other records depend on stay with a pseudonymised
//! account: the ledger (bookkeeping), the audit log (security) and the vote history are append-only by design.

use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

/// Everything about one account as JSON. No secrets (password hash, TOTP secret, token hashes).
pub async fn export(pool: &PgPool, account_id: Uuid) -> Result<serde_json::Value, StoreError> {
    // (key, query returning one JSON value for `$1`)
    const PARTS: &[(&str, &str)] = &[
        (
            "account",
            "SELECT to_jsonb(t) FROM (SELECT a.id, a.email::text AS email, a.display_name, a.locale, a.status, \
             a.created_at, a.email_verified_at, \
             EXISTS (SELECT 1 FROM account_totp x WHERE x.account_id = a.id AND x.confirmed_at IS NOT NULL) AS two_factor \
             FROM account a WHERE a.id = $1) t",
        ),
        (
            "sessions",
            "SELECT COALESCE(jsonb_agg(t ORDER BY t.created_at), '[]') FROM (SELECT created_at, last_seen_at, \
             expires_at, host(ip) AS ip, user_agent FROM session WHERE account_id = $1) t",
        ),
        (
            "sign_in_accounts",
            "SELECT COALESCE(jsonb_agg(t ORDER BY t.provider), '[]') FROM (SELECT provider, subject, email, display_name, \
             created_at, last_used_at FROM account_identity WHERE account_id = $1) t",
        ),
        (
            "passkeys",
            "SELECT COALESCE(jsonb_agg(t ORDER BY t.created_at), '[]') FROM (SELECT name, backed_up AS synced, \
             created_at, last_used_at FROM passkey WHERE account_id = $1) t",
        ),
        (
            "roles",
            "SELECT COALESCE(jsonb_agg(t), '[]') FROM (SELECT role_id, granted_at FROM account_role WHERE account_id = $1) t",
        ),
        (
            "game_accounts",
            "SELECT COALESCE(jsonb_agg(t ORDER BY t.linked_at), '[]') FROM (SELECT realm_id, game_account_id, userid, \
             created_by_cp, linked_at FROM game_account_link WHERE account_id = $1) t",
        ),
        (
            "character_profiles",
            "SELECT COALESCE(jsonb_agg(t), '[]') FROM (SELECT realm_id, char_id, public, show_equipment, updated_at \
             FROM char_profile WHERE account_id = $1) t",
        ),
        (
            "inbox",
            "SELECT COALESCE(jsonb_agg(t ORDER BY t.created_at), '[]') FROM (SELECT source, item, state, realm_id, \
             target, game_account_id, char_id, note, created_at, updated_at FROM escrow_item WHERE account_id = $1) t",
        ),
        (
            "ledger",
            "SELECT COALESCE(jsonb_agg(t ORDER BY t.id), '[]') FROM (SELECT id, currency, amount, balance_after, reason, \
             ref_type, ref_id, created_at FROM ledger_entry WHERE account_id = $1) t",
        ),
        (
            "donations",
            "SELECT COALESCE(jsonb_agg(t ORDER BY t.created_at), '[]') FROM (SELECT id, provider, package, amount, \
             currency, credits, state, refunded_amount, dispute, reversed, shortfall, paid_at, created_at \
             FROM payment WHERE account_id = $1) t",
        ),
        (
            "shop_orders",
            "SELECT COALESCE(jsonb_agg(t ORDER BY t.created_at), '[]') FROM (SELECT id, name, items, currency, price, \
             created_at, refunded_at, refund_reason FROM shop_order WHERE account_id = $1) t",
        ),
        (
            "attendance",
            "SELECT COALESCE(jsonb_agg(t ORDER BY t.day), '[]') FROM (SELECT day, streak, step, reward, created_at \
             FROM attendance_claim WHERE account_id = $1) t",
        ),
        (
            "votes",
            "SELECT COALESCE(jsonb_agg(t ORDER BY t.created_at), '[]') FROM (SELECT site_id, result, voter_ip, \
             created_at FROM vote_event WHERE account_id = $1) t",
        ),
        (
            "tickets",
            "SELECT COALESCE(jsonb_agg(t ORDER BY t.id), '[]') FROM (SELECT k.id, k.category, k.subject, k.realm_id, \
             k.state, k.created_at, k.updated_at, \
             (SELECT COALESCE(jsonb_agg(m ORDER BY m.id), '[]') FROM (SELECT x.id, x.staff, x.body, x.created_at, \
              (SELECT COALESCE(jsonb_agg(jsonb_build_object('type', 'image/webp', 'width', p.width, 'height', p.height, \
               'data_base64', translate(encode(p.bytes, 'base64'), E'\\n', '')) ORDER BY p.created_at), '[]') \
               FROM ticket_attachment p WHERE p.message_id = x.id) AS attachments \
              FROM ticket_message x WHERE x.ticket_id = k.id AND NOT x.internal) m) AS messages \
             FROM ticket k WHERE k.account_id = $1) t",
        ),
        (
            "audit_log",
            "SELECT COALESCE(jsonb_agg(t ORDER BY t.at), '[]') FROM (SELECT at, action, target, realm_id, host(ip) AS ip, \
             details FROM audit_log WHERE actor_id = $1 OR target = $1::text) t",
        ),
    ];
    let mut out = serde_json::Map::new();
    for (key, sql) in PARTS {
        let v: Option<serde_json::Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(*sql))
            .bind(account_id)
            .fetch_one(pool)
            .await?;
        out.insert((*key).to_owned(), v.unwrap_or(serde_json::Value::Null));
    }
    Ok(serde_json::Value::Object(out))
}

/// Who the account was, for the goodbye mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Former {
    pub email: String,
    pub display_name: String,
    pub locale: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deleted {
    Done(Former),
    /// Rewards are on their way into the game; deleting now could lose them or leave them unclear.
    DeliveriesOpen(i64),
    /// Staff roles must be taken away first (and the last administrator can never go).
    Staff,
    /// No such account, or deleted already.
    NotFound,
}

/// Deletes the account's personal data in one transaction (see the module comment for what stays).
pub async fn delete(pool: &PgPool, account_id: Uuid) -> Result<Deleted, StoreError> {
    let mut tx = pool.begin().await?;
    let row: Option<(String, String, String, String)> = sqlx::query_as(
        "SELECT email::text, display_name, locale, status FROM account WHERE id = $1 FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((email, display_name, locale, _)) = row.filter(|r| r.3 != "deleted") else {
        return Ok(Deleted::NotFound);
    };
    let staff: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM account_role WHERE account_id = $1)")
            .bind(account_id)
            .fetch_one(&mut *tx)
            .await?;
    if staff {
        return Ok(Deleted::Staff);
    }
    let open: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM escrow_item WHERE account_id = $1 AND state IN ('delivering', 'in_game', 'needs_review')",
    )
    .bind(account_id)
    .fetch_one(&mut *tx)
    .await?;
    if open > 0 {
        return Ok(Deleted::DeliveriesOpen(open));
    }
    for sql in [
        "UPDATE escrow_item SET state = 'revoked', note = 'account deleted', updated_at = now() \
         WHERE account_id = $1 AND state = 'pending'",
        "DELETE FROM session WHERE account_id = $1",
        "DELETE FROM account_totp WHERE account_id = $1",
        "DELETE FROM email_token WHERE account_id = $1",
        "DELETE FROM login_code WHERE account_id = $1",
        "DELETE FROM game_account_link WHERE account_id = $1",
        "DELETE FROM char_profile WHERE account_id = $1",
        "DELETE FROM vote_token WHERE account_id = $1",
        "DELETE FROM account_identity WHERE account_id = $1",
        "DELETE FROM passkey WHERE account_id = $1",
        "DELETE FROM webauthn_challenge WHERE account_id = $1",
        "DELETE FROM ticket_attachment WHERE uploader_id = $1 AND message_id IS NULL",
        "DELETE FROM ticket WHERE account_id = $1",
        "UPDATE vote_event SET voter = NULL, voter_ip = NULL, source_ip = NULL WHERE account_id = $1",
        "UPDATE account SET email = 'deleted+' || id || '@invalid', display_name = 'Deleted account', \
         password_hash = NULL, email_verified_at = NULL, locked_until = NULL, status = 'deleted', username = NULL, signup_secret = NULL, avatar = NULL, \
         auth_epoch = auth_epoch + 1 WHERE id = $1",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(account_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Deleted::Done(Former {
        email,
        display_name,
        locale,
    }))
}
