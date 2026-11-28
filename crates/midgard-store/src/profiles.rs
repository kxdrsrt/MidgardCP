//! Public character profiles (migration 0011).

use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Privacy {
    pub public: bool,
    pub show_equipment: bool,
}

/// The owner's setting for a character (defaults: private).
pub async fn get(
    pool: &PgPool,
    account: Uuid,
    realm: &str,
    char_id: u32,
) -> Result<Privacy, StoreError> {
    let row: Option<(bool, bool)> = sqlx::query_as(
        "SELECT public, show_equipment FROM char_profile WHERE realm_id = $1 AND char_id = $2 AND account_id = $3",
    )
    .bind(realm)
    .bind(char_id as i32)
    .bind(account)
    .fetch_optional(pool)
    .await?;
    Ok(row
        .map(|(public, show_equipment)| Privacy {
            public,
            show_equipment,
        })
        .unwrap_or_default())
}

/// Stores the owner's setting; a new owner of the character replaces the previous one's.
pub async fn set(
    pool: &PgPool,
    account: Uuid,
    realm: &str,
    char_id: u32,
    p: Privacy,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO char_profile (realm_id, char_id, account_id, public, show_equipment) VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (realm_id, char_id) DO UPDATE SET account_id = $3, public = $4, show_equipment = $5, updated_at = now()",
    )
    .bind(realm)
    .bind(char_id as i32)
    .bind(account)
    .bind(p.public)
    .bind(p.show_equipment)
    .execute(pool)
    .await?;
    Ok(())
}

/// The setting for a public view: only if public **and** the game account `game_account` is still linked to the web
/// account that published it.
pub async fn visible(
    pool: &PgPool,
    realm: &str,
    char_id: u32,
    game_account: u32,
) -> Result<Option<Privacy>, StoreError> {
    let row: Option<bool> = sqlx::query_scalar(
        "SELECT p.show_equipment FROM char_profile p \
         JOIN game_account_link l ON l.account_id = p.account_id AND l.realm_id = p.realm_id \
         WHERE p.realm_id = $1 AND p.char_id = $2 AND p.public AND l.game_account_id = $3",
    )
    .bind(realm)
    .bind(char_id as i32)
    .bind(game_account as i32)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|show_equipment| Privacy {
        public: true,
        show_equipment,
    }))
}

/// Characters with a public profile in a realm (for links in rankings).
pub async fn public_ids(pool: &PgPool, realm: &str) -> Result<Vec<u32>, StoreError> {
    let ids: Vec<i32> =
        sqlx::query_scalar("SELECT char_id FROM char_profile WHERE realm_id = $1 AND public")
            .bind(realm)
            .fetch_all(pool)
            .await?;
    Ok(ids.into_iter().map(|i| i as u32).collect())
}
