//! Shared test setup: a fresh Postgres and MariaDB database (rAthena schema + companion tables) per [`Env`].
#![allow(dead_code)]

use std::collections::HashMap;
use std::time::Duration;

use midgard_delivery::Realm;
use midgard_rathena::delivery::{ItemSpec, RodexLimits};
use midgard_store::escrow;
use rand::Rng;
use sqlx::{AssertSqlSafe, MySqlPool, PgPool};
use uuid::Uuid;

pub fn var(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(v) => Some(v),
        Err(_) if std::env::var("MIDGARD_REQUIRE_DB").is_ok_and(|v| v == "1") => {
            panic!("{name} is not set but MIDGARD_REQUIRE_DB=1")
        }
        Err(_) => None,
    }
}

pub struct Env {
    pub pg: PgPool,
    pub pg_admin: PgPool,
    pub pg_name: String,
    /// URL of this test's Postgres database.
    pub pg_url: String,
    pub my: MySqlPool,
    pub my_admin: MySqlPool,
    pub my_name: String,
    /// URL of this test's MariaDB database.
    pub my_url: String,
    pub account: Uuid,
    pub game_account: u32,
    pub char_id: u32,
    pub other_char: u32,
}

impl Env {
    pub async fn new() -> Option<Self> {
        let pg_url = var("MIDGARD_TEST_PG")?;
        let my_url = var("MIDGARD_TEST_MARIADB_ROOT")?;
        let rathena = var("RATHENA_DIR")?;
        let suffix: u32 = rand::rng().random();
        let name = format!("mcp_test_{suffix:08x}");

        let pg_admin = PgPool::connect(&pg_url).await.unwrap();
        sqlx::query(AssertSqlSafe(format!("CREATE DATABASE {name}")))
            .execute(&pg_admin)
            .await
            .unwrap();
        let base = pg_url.rsplit_once('/').unwrap().0;
        // Built like production's pool (midgard_store::pool_options): the chaos test kills futures on it.
        let pg = midgard_store::pool_options()
            .connect(&format!("{base}/{name}"))
            .await
            .unwrap();
        midgard_store::migrate(&pg).await.unwrap();
        let account = escrow::create_account(&pg, &format!("{name}@example.org"), "Tester")
            .await
            .unwrap();

        let my_admin = MySqlPool::connect(&my_url).await.unwrap();
        sqlx::query(AssertSqlSafe(format!("CREATE DATABASE `{name}`")))
            .execute(&my_admin)
            .await
            .unwrap();
        let my = sqlx::mysql::MySqlPoolOptions::new()
            .max_connections(10)
            .connect(&format!("{my_url}/{name}"))
            .await
            .unwrap();
        let main = std::fs::read_to_string(format!("{rathena}/sql-files/main.sql")).unwrap();
        sqlx::raw_sql(AssertSqlSafe(main))
            .execute(&my)
            .await
            .unwrap();
        let companion = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../companion/sql/midgardcp_tables.sql"
        ))
        .unwrap();
        sqlx::raw_sql(AssertSqlSafe(companion))
            .execute(&my)
            .await
            .unwrap();

        let game_account = sqlx::query("INSERT INTO `login` (`userid`, `user_pass`, `sex`, `email`) VALUES ('tester', 'x', 'M', 'a@b.c')")
            .execute(&my).await.unwrap().last_insert_id() as u32;
        let other = sqlx::query("INSERT INTO `login` (`userid`, `user_pass`, `sex`, `email`) VALUES ('other', 'x', 'F', 'a@b.c')")
            .execute(&my).await.unwrap().last_insert_id() as u32;
        let char_id = sqlx::query(
            "INSERT INTO `char` (`account_id`, `char_num`, `name`) VALUES (?, 0, 'Tester')",
        )
        .bind(game_account)
        .execute(&my)
        .await
        .unwrap()
        .last_insert_id() as u32;
        let other_char = sqlx::query(
            "INSERT INTO `char` (`account_id`, `char_num`, `name`) VALUES (?, 0, 'Other')",
        )
        .bind(other)
        .execute(&my)
        .await
        .unwrap()
        .last_insert_id() as u32;

        Some(Self {
            pg,
            pg_admin,
            pg_url: format!("{base}/{name}"),
            pg_name: name.clone(),
            my,
            my_admin,
            my_url: format!("{my_url}/{name}"),
            my_name: name,
            account,
            game_account,
            char_id,
            other_char,
        })
    }

    pub async fn realm(&self, packetver: u32) -> Realm {
        let report = midgard_rathena::probe::probe(
            "t",
            &self.my,
            &self.my,
            Default::default(),
            Some(packetver),
        )
        .await
        .unwrap();
        assert!(
            report.capabilities.rodex && report.capabilities.receipt && report.capabilities.claim
        );
        Realm {
            id: "t".into(),
            write: self.my.clone(),
            caps: report.capabilities,
            rodex: Some(RodexLimits::for_packetver(packetver)),
            mail_return_days: 15,
            recall_margin: Duration::from_secs(86_400),
            sender: "MidgardCP".into(),
        }
    }

    pub fn realms(realm: &Realm) -> HashMap<String, Realm> {
        HashMap::from([(realm.id.clone(), realm.clone())])
    }

    pub async fn item(&self, nameid: u32, amount: u32) -> Uuid {
        escrow::create(
            &self.pg,
            self.account,
            "test",
            &serde_json::to_value(ItemSpec::simple(nameid, amount)).unwrap(),
        )
        .await
        .unwrap()
    }

    pub async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(AssertSqlSafe(sql.to_string()))
            .fetch_one(&self.my)
            .await
            .unwrap()
    }

    pub async fn state(&self, id: Uuid) -> String {
        escrow::get(&self.pg, id).await.unwrap().unwrap().state
    }

    pub async fn drop(self) {
        self.pg.close().await;
        let _ = sqlx::query(AssertSqlSafe(format!(
            "DROP DATABASE {} WITH (FORCE)",
            self.pg_name
        )))
        .execute(&self.pg_admin)
        .await;
        self.my.close().await;
        let _ = sqlx::query(AssertSqlSafe(format!("DROP DATABASE `{}`", self.my_name)))
            .execute(&self.my_admin)
            .await;
    }
}
