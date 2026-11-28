//! FluxCP's own tables in the realm database (`cp_cmsnews`, `cp_cmspages`, `cp_credits`; rathena/FluxCP
//! `data/schemas/logindb`), read once to move a server from FluxCP to MidgardCP. Read only; FluxCP keeps working
//! until the operator switches it off.
//!
//! FluxCP creates its tables as `latin1`, and many installs wrote UTF-8 through a latin1 connection, so the column
//! holds UTF-8 bytes. Text is therefore read as bytes: valid UTF-8 is taken as it is, anything else as Windows-1252.

use sqlx::{MySqlPool, Row};

#[derive(Debug, Clone)]
pub struct News {
    pub id: i64,
    pub title: String,
    /// HTML from FluxCP's editor.
    pub body: String,
    /// "Read more" address, may be empty.
    pub link: String,
    /// `YYYY-MM-DDTHH:MM:SS` in the server's time; `None` for zero dates.
    pub created: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Page {
    pub id: i64,
    pub path: String,
    pub title: String,
    pub body: String,
}

/// `None` if the table does not exist (FluxCP without the CMS addon, or no FluxCP at all).
fn optional<T>(r: Result<T, sqlx::Error>) -> Result<Option<T>, sqlx::Error> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("42S02") => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|b| cp1252(*b)).collect(),
    }
}

fn cp1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9f => HIGH[usize::from(b - 0x80)],
        _ => char::from(b),
    }
}

fn get_text(r: &sqlx::mysql::MySqlRow, col: &str) -> String {
    text(&r.get::<Option<Vec<u8>>, _>(col).unwrap_or_default())
}

pub async fn news(read: &MySqlPool) -> Result<Option<Vec<News>>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT CAST(`id` AS SIGNED) AS id, CAST(`title` AS BINARY) AS title, CAST(`body` AS BINARY) AS body, \
         CAST(`link` AS BINARY) AS link, \
         IF(`created` < '1971-01-01', NULL, DATE_FORMAT(`created`, '%Y-%m-%dT%H:%i:%s')) AS created \
         FROM `cp_cmsnews` ORDER BY `id`",
    )
    .fetch_all(read)
    .await;
    Ok(optional(rows)?.map(|rows| {
        rows.iter()
            .map(|r| News {
                id: r.get("id"),
                title: get_text(r, "title"),
                body: get_text(r, "body"),
                link: get_text(r, "link"),
                created: r.get("created"),
            })
            .collect()
    }))
}

pub async fn pages(read: &MySqlPool) -> Result<Option<Vec<Page>>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT CAST(`id` AS SIGNED) AS id, CAST(`path` AS BINARY) AS path, CAST(`title` AS BINARY) AS title, \
         CAST(`body` AS BINARY) AS body FROM `cp_cmspages` ORDER BY `id`",
    )
    .fetch_all(read)
    .await;
    Ok(optional(rows)?.map(|rows| {
        rows.iter()
            .map(|r| Page {
                id: r.get("id"),
                path: get_text(r, "path"),
                title: get_text(r, "title"),
                body: get_text(r, "body"),
            })
            .collect()
    }))
}

/// `(game account, balance)` for every positive FluxCP credit balance.
pub async fn credits(read: &MySqlPool) -> Result<Option<Vec<(u32, i64)>>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT CAST(`account_id` AS SIGNED) AS a, CAST(`balance` AS SIGNED) AS b FROM `cp_credits` \
         WHERE `balance` > 0 ORDER BY `account_id`",
    )
    .fetch_all(read)
    .await;
    Ok(optional(rows)?.map(|rows| {
        rows.iter()
            .filter_map(|r| {
                let a: i64 = r.get("a");
                Some((u32::try_from(a).ok()?, r.get::<i64, _>("b")))
            })
            .collect()
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn utf8_bytes_stay_and_latin1_bytes_are_windows_1252() {
        assert_eq!(super::text("Grüße €".as_bytes()), "Grüße €");
        assert_eq!(super::text(b"Gr\xfc\xdfe \x80 \x93x\x94"), "Grüße € “x”");
    }
}
