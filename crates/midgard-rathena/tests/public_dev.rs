//! Public queries (online, rankings, castles) against rAthena's real `main.sql`/`logs.sql` in a fresh database.
//! Needs MIDGARD_TEST_MARIADB_ROOT and RATHENA_DIR (skipped otherwise; MIDGARD_REQUIRE_DB=1 makes that a failure).

use midgard_rathena::public::{self, CharRanking, OnlineCount};
use sqlx::{AssertSqlSafe, MySqlPool};

fn var(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(v) => Some(v),
        Err(_) if std::env::var("MIDGARD_REQUIRE_DB").is_ok_and(|v| v == "1") => {
            panic!("{name} is not set but MIDGARD_REQUIRE_DB=1")
        }
        Err(_) => None,
    }
}

struct Db {
    pool: MySqlPool,
    admin: MySqlPool,
    name: String,
    rathena: String,
}

impl Db {
    async fn new() -> Option<Self> {
        let url = var("MIDGARD_TEST_MARIADB_ROOT")?;
        let rathena = var("RATHENA_DIR")?;
        let name = format!(
            "mcp_test_{:08x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
                ^ std::process::id()
        );
        let admin = MySqlPool::connect(&url).await.unwrap();
        sqlx::query(AssertSqlSafe(format!("CREATE DATABASE `{name}`")))
            .execute(&admin)
            .await
            .unwrap();
        let pool = MySqlPool::connect(&format!("{url}/{name}")).await.unwrap();
        let main = std::fs::read_to_string(format!("{rathena}/sql-files/main.sql")).unwrap();
        sqlx::raw_sql(AssertSqlSafe(main))
            .execute(&pool)
            .await
            .unwrap();
        Some(Self {
            pool,
            admin,
            name,
            rathena,
        })
    }

    async fn logs(&self) {
        let logs = std::fs::read_to_string(format!("{}/sql-files/logs.sql", self.rathena)).unwrap();
        sqlx::raw_sql(AssertSqlSafe(logs))
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn exec(&self, sql: &str) {
        sqlx::raw_sql(AssertSqlSafe(sql.to_string()))
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn drop(self) {
        self.pool.close().await;
        sqlx::query(AssertSqlSafe(format!("DROP DATABASE `{}`", self.name)))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}

const GM: i32 = 10;

/// Accounts 2000001 (player), 2000002 (player), 2000003 (GM 99).
async fn seed(db: &Db) {
    db.exec(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`, `group_id`) VALUES
           (2000001, 'p1', 'x', 'M', 'a@b.c', 0), (2000002, 'p2', 'x', 'F', 'a@b.c', 5), (2000003, 'gm', 'x', 'M', 'a@b.c', 99);
         INSERT INTO `char` (`char_id`, `account_id`, `char_num`, `name`, `class`, `base_level`, `job_level`, `base_exp`, `zeny`, `guild_id`, `online`) VALUES
           (150001, 2000001, 0, 'Knighty', 7, 99, 50, 10, 500, 1, 1),
           (150002, 2000001, 1, 'Peco', 13, 99, 50, 20, 100, 0, 0),
           (150003, 2000002, 0, 'Seller', 5, 60, 40, 0, 9000000, 1, 1),
           (150004, 2000002, 1, 'Rune', 4054, 175, 60, 0, 1, 0, 0),
           (150005, 2000003, 0, 'GameMaster', 0, 255, 70, 0, 999999999, 2, 1);
         INSERT INTO `vendings` (`id`, `account_id`, `char_id`, `sex`, `map`, `x`, `y`, `title`, `autotrade`) VALUES
           (1, 2000002, 150003, 'F', 'prontera', 150, 150, '<b>cheap</b>', 1);
         INSERT INTO `guild` (`guild_id`, `name`, `char_id`, `master`, `guild_lv`, `exp`, `average_lv`, `emblem_id`) VALUES
           (1, 'Burning', 150001, 'Knighty', 10, 5000, 80, 3), (2, 'Staff', 150005, 'GameMaster', 50, 1, 1, 0);
         INSERT INTO `guild_member` (`guild_id`, `char_id`) VALUES (1, 150001), (1, 150003), (2, 150005);
         INSERT INTO `guild_castle` (`castle_id`, `guild_id`) VALUES (0, 1), (1, 1), (2, 0), (3, 2);
         INSERT INTO `char_reg_num` (`char_id`, `key`, `index`, `value`) VALUES
           (150001, 'PvPKills', 0, 12), (150001, 'PvPDeaths', 0, 3),
           (150003, 'PvPKills', 0, 12),
           (150004, 'pvpkills', 0, 99),
           (150005, 'PvPKills', 0, 500);",
    )
    .await;
}

#[tokio::test]
async fn online_rankings_and_castles() {
    let Some(db) = Db::new().await else { return };
    seed(&db).await;
    let p = &db.pool;

    assert_eq!(
        public::online_count(p, GM).await.unwrap(),
        OnlineCount {
            players: 1,
            autotraders: 1
        },
        "the GM is neither listed nor counted"
    );
    let who = public::who_is_online(p, GM, 100).await.unwrap();
    assert_eq!(who.len(), 2);
    assert_eq!(
        (
            who[0].name.as_str(),
            who[0].autotrade,
            who[0].guild.as_deref()
        ),
        ("Knighty", false, Some("Burning"))
    );
    assert!(who[1].autotrade);

    let base = public::char_ranking(p, CharRanking::Base, GM, &[], 100)
        .await
        .unwrap();
    let names: Vec<&str> = base.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        ["Rune", "Peco", "Knighty", "Seller"],
        "level, then exp; GM left out"
    );
    assert_eq!(base[0].rank, 1);
    let knights = public::char_ranking(
        p,
        CharRanking::Base,
        GM,
        &midgard_rathena::jobs::same_class(7),
        100,
    )
    .await
    .unwrap();
    assert_eq!(
        knights.len(),
        2,
        "Knight includes the mounted Knight (class 13)"
    );
    let zeny = public::char_ranking(p, CharRanking::Zeny, GM, &[], 1)
        .await
        .unwrap();
    assert_eq!(
        (zeny[0].name.as_str(), zeny[0].value),
        ("Seller", 9_000_000)
    );

    let pvp = public::char_ranking(
        p,
        CharRanking::Pvp {
            kills: "PvPKills",
            deaths: "PvPDeaths",
        },
        GM,
        &[],
        100,
    )
    .await
    .unwrap();
    let rows: Vec<(&str, i64, Option<i64>)> = pvp
        .iter()
        .map(|c| (c.name.as_str(), c.value, c.deaths))
        .collect();
    assert_eq!(
        rows,
        [
            ("Rune", 99, Some(0)),
            ("Seller", 12, Some(0)),
            ("Knighty", 12, Some(3))
        ],
        "fewer deaths first on equal kills; variable names match without case like in rAthena scripts"
    );

    assert!(
        public::mvp_ranking(p, p, GM, 10).await.unwrap().is_none(),
        "no mvplog table"
    );
    db.logs().await;
    db.exec(
        "INSERT INTO `mvplog` (`mvp_date`, `kill_char_id`, `monster_id`, `map`) VALUES
           (NOW(), 150001, 1038, 'x'), (NOW(), 150004, 1038, 'x'), (NOW(), 150004, 1039, 'x'), (NOW(), 150005, 1039, 'x');",
    )
    .await;
    let mvp = public::mvp_ranking(p, p, GM, 10).await.unwrap().unwrap();
    let rows: Vec<(u32, &str, i64)> = mvp
        .iter()
        .map(|c| (c.rank, c.name.as_str(), c.value))
        .collect();
    assert_eq!(rows, [(1, "Rune", 2), (2, "Knighty", 1)]);

    let guilds = public::guild_ranking(p, GM, 10).await.unwrap();
    assert_eq!(guilds.len(), 1, "the GM's guild is left out");
    let g = &guilds[0];
    assert_eq!(
        (g.name.as_str(), g.members, g.castles, g.emblem_id),
        ("Burning", 2, 2, 3)
    );

    let castles = public::castle_owners(p).await.unwrap();
    assert_eq!(castles.len(), 4);
    assert_eq!(castles[0].guild_name.as_deref(), Some("Burning"));
    assert_eq!(
        (castles[2].guild_id, castles[2].guild_name.as_deref()),
        (0, None)
    );
    db.drop().await;
}

/// docs/10-roadmap.md M3: rankings over 10 000 characters (uncached query time, printed for the record).
#[tokio::test]
async fn ranking_query_over_ten_thousand_characters() {
    let Some(db) = Db::new().await else { return };
    let mut sql = String::from(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`) VALUES ",
    );
    sql += &(0..2500)
        .map(|i| format!("({}, 'u{i}', 'x', 'M', 'a@b.c')", 2_000_001 + i))
        .collect::<Vec<_>>()
        .join(",");
    db.exec(&sql).await;
    let mut sql = String::from(
        "INSERT INTO `char` (`account_id`, `char_num`, `name`, `class`, `base_level`, `job_level`, `base_exp`, `zeny`, `online`) VALUES ",
    );
    sql += &(0..10_000u32)
        .map(|i| {
            format!(
                "({}, {}, 'c{i}', {}, {}, {}, {}, {}, {})",
                2_000_001 + i / 4,
                i % 4,
                [7, 4054, 0, 4008][(i % 4) as usize],
                1 + i * 7919 % 250,
                1 + i % 70,
                i * 31 % 1000,
                i * 104_729 % 5_000_000,
                u32::from(i % 10 == 0)
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    db.exec(&sql).await;
    let p = &db.pool;
    for kind in [CharRanking::Base, CharRanking::Zeny] {
        public::char_ranking(p, kind, GM, &[], 100).await.unwrap();
        let t = std::time::Instant::now();
        let r = public::char_ranking(p, kind, GM, &[], 100).await.unwrap();
        eprintln!(
            "{kind:?}: {:.1} ms for top 100 of 10 000",
            t.elapsed().as_secs_f64() * 1000.0
        );
        assert_eq!(r.len(), 100);
    }
    let t = std::time::Instant::now();
    let c = public::online_count(p, GM).await.unwrap();
    eprintln!("online count: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
    assert_eq!(c.players, 1000);
    db.drop().await;
}
