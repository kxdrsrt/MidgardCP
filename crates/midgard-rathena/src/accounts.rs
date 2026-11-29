//! Game accounts (`login` table): create (`CreateGameAccount`, docs/02 §4), check credentials for linking, list.

use midgard_core::PasswordScheme;
use serde::Serialize;
use sqlx::{MySqlPool, Row};

use crate::password;

#[derive(Debug, thiserror::Error)]
pub enum GameAccountError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("user name is taken")]
    Taken,
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// rAthena: `userid varchar(23)`, at least 4 (`new_acc_length_limit`). MidgardCP allows letters, digits and `_`
/// so names work in every client and in URLs.
pub fn check_userid(userid: &str) -> Result<(), GameAccountError> {
    let ok = (4..=23).contains(&userid.len())
        && userid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(GameAccountError::Invalid("userid_invalid"))
    }
}

/// The client sends at most 23 bytes; printable ASCII without spaces avoids code page and copy-and-paste trouble.
pub fn check_password(pw: &str) -> Result<(), GameAccountError> {
    let ok = (4..=23).contains(&pw.len()) && pw.bytes().all(|b| (0x21..0x7f).contains(&b));
    if ok {
        Ok(())
    } else {
        Err(GameAccountError::Invalid("game_password_invalid"))
    }
}

/// `login.email varchar(39)`; longer addresses get rAthena's placeholder.
fn game_email(email: &str) -> &str {
    if email.len() <= 39 { email } else { "a@a.com" }
}

/// Creates a game account; returns its `account_id`. The insert checks the name in the same statement (the
/// `login` table is MyISAM: a single statement holds the table lock, so two requests cannot both create the name).
///
/// With `account_id` the account gets that id (the master account's reserved one). If the id is in use already (a row
/// somebody made by hand) the account gets the next free ordinary id instead and the caller sees the id that was used.
pub async fn create(
    write: &MySqlPool,
    scheme: PasswordScheme,
    userid: &str,
    pw: &str,
    sex: char,
    email: &str,
    account_id: Option<u32>,
) -> Result<u32, GameAccountError> {
    check_userid(userid)?;
    check_password(pw)?;
    if !matches!(sex, 'M' | 'F') {
        return Err(GameAccountError::Invalid("sex_invalid"));
    }
    if let Some(id) = account_id {
        let res = sqlx::query(
            "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`, `group_id`) \
             SELECT ?, ?, ?, ?, ?, 0 FROM DUAL WHERE NOT EXISTS (SELECT 1 FROM `login` WHERE `userid` = ?) \
             AND NOT EXISTS (SELECT 1 FROM `login` WHERE `account_id` = ?)",
        )
        .bind(id)
        .bind(userid)
        .bind(password::hash(scheme, pw))
        .bind(sex.to_string())
        .bind(game_email(email))
        .bind(userid)
        .bind(id)
        .execute(write)
        .await?;
        if res.rows_affected() == 1 {
            return Ok(id);
        }
        if userid_exists(write, userid).await? {
            return Err(GameAccountError::Taken);
        }
        tracing::warn!(
            account_id = id,
            "reserved game account id is in use: taking an ordinary id"
        );
    }
    let res = sqlx::query(
        "INSERT INTO `login` (`userid`, `user_pass`, `sex`, `email`, `group_id`) \
         SELECT ?, ?, ?, ?, 0 FROM DUAL WHERE NOT EXISTS (SELECT 1 FROM `login` WHERE `userid` = ?)",
    )
    .bind(userid)
    .bind(password::hash(scheme, pw))
    .bind(sex.to_string())
    .bind(game_email(email))
    .bind(userid)
    .execute(write)
    .await?;
    if res.rows_affected() == 0 {
        return Err(GameAccountError::Taken);
    }
    Ok(res.last_insert_id() as u32)
}

/// `true` if a game account with this name exists (case rules are the database's).
pub async fn userid_exists(read: &MySqlPool, userid: &str) -> Result<bool, GameAccountError> {
    let row = sqlx::query("SELECT 1 FROM `login` WHERE `userid` = ? LIMIT 1")
        .bind(userid)
        .fetch_optional(read)
        .await?;
    Ok(row.is_some())
}

/// For linking an existing account: `Some((account_id, userid as stored))` if the credentials are right.
/// Server accounts (`sex = 'S'`, inter-server login) can never be linked.
pub async fn check_login(
    read: &MySqlPool,
    scheme: PasswordScheme,
    userid: &str,
    pw: &str,
) -> Result<Option<(u32, String)>, GameAccountError> {
    let row = sqlx::query(
        "SELECT `account_id`, CAST(`userid` AS CHAR), CAST(`user_pass` AS CHAR), `sex` FROM `login` WHERE `userid` = ? LIMIT 1",
    )
    .bind(userid)
    .fetch_optional(read)
    .await?;
    // Same work whether the name exists or not.
    let (id, name, stored, sex): (u32, String, String, String) = match row {
        Some(r) => (r.try_get(0)?, r.try_get(1)?, r.try_get(2)?, r.try_get(3)?),
        None => (0, String::new(), "0".repeat(32), "S".into()),
    };
    let ok = password::verify(scheme, pw, &stored);
    Ok((ok && id != 0 && sex != "S").then_some((id, name)))
}

#[derive(Debug, Clone, Serialize)]
pub struct GameAccountInfo {
    pub account_id: u32,
    pub userid: String,
    pub sex: String,
    /// `login.state` ≠ 0 = blocked; `unban_time` > now = banned for a while.
    pub blocked: bool,
    pub last_login: Option<String>,
    pub characters: i64,
    pub online: bool,
}

pub async fn info(read: &MySqlPool, ids: &[i32]) -> Result<Vec<GameAccountInfo>, GameAccountError> {
    let mut out = Vec::with_capacity(ids.len());
    for &id in ids {
        let row = sqlx::query(
            "SELECT l.`account_id`, CAST(l.`userid` AS CHAR), CAST(l.`sex` AS CHAR), \
             CAST(l.`state` <> 0 OR l.`unban_time` > UNIX_TIMESTAMP() AS SIGNED), CAST(l.`lastlogin` AS CHAR), \
             (SELECT COUNT(*) FROM `char` c WHERE c.`account_id` = l.`account_id` AND c.`delete_date` = 0), \
             CAST(EXISTS (SELECT 1 FROM `char` c WHERE c.`account_id` = l.`account_id` AND c.`online` <> 0) AS SIGNED) \
             FROM `login` l WHERE l.`account_id` = ?",
        )
        .bind(id)
        .fetch_optional(read)
        .await?;
        if let Some(r) = row {
            out.push(GameAccountInfo {
                account_id: r.try_get(0)?,
                userid: r.try_get(1)?,
                sex: r.try_get(2)?,
                blocked: r.try_get::<i64, _>(3)? != 0,
                last_login: r.try_get(4)?,
                characters: r.try_get(5)?,
                online: r.try_get::<i64, _>(6)? != 0,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules() {
        assert!(check_userid("Tester_01").is_ok());
        assert!(
            check_userid("abc").is_err()
                && check_userid("a b c d").is_err()
                && check_userid(&"x".repeat(24)).is_err()
        );
        assert!(check_password("geheim1").is_ok() && check_password("1234").is_ok());
        assert!(
            check_password("abc").is_err()
                && check_password("mit leerzeichen").is_err()
                && check_password("ümlaut99").is_err()
                && check_password(&"x".repeat(24)).is_err()
        );
        assert_eq!(
            game_email(&format!("{}@example.org", "a".repeat(40))),
            "a@a.com"
        );
    }
}
