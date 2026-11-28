//! Probe against real rAthena schemas from `docker/docker-compose.dev.yml`.
//! Runs only when `MIDGARD_TEST_MARIADB` is set, e.g. `mysql://midgard_ro:ro-dev@127.0.0.1:53306`;
//! with `MIDGARD_REQUIRE_DB=1` a missing variable fails the test.

use midgard_core::DeliveryMode;
use midgard_rathena::probe;
use sqlx::mysql::MySqlPoolOptions;

async fn report(db: &str, delivery: DeliveryMode) -> Option<midgard_rathena::ProbeReport> {
    let base = match std::env::var("MIDGARD_TEST_MARIADB") {
        Ok(v) => v,
        Err(_) if std::env::var("MIDGARD_REQUIRE_DB").is_ok_and(|v| v == "1") => {
            panic!("MIDGARD_TEST_MARIADB is not set but MIDGARD_REQUIRE_DB=1")
        }
        Err(_) => return None,
    };
    let pool = MySqlPoolOptions::new()
        .connect(&format!("{base}/{db}"))
        .await
        .expect("connect");
    Some(
        probe::probe(db, &pool, &pool, delivery, Some(20180620))
            .await
            .expect("probe"),
    )
}

#[tokio::test]
async fn hr_schema_with_odinguard_is_ready_for_claim() {
    let Some(r) = report("ragnarok_hr", DeliveryMode::Claim).await else {
        return;
    };
    assert_eq!(r.status, "ok", "{:?}", r.problems);
    assert!(r.delivery_ready);
    let c = &r.capabilities;
    assert!(c.rodex && c.enchantgrade && c.random_options && c.odinguard && c.receipt && c.claim);
    assert!(
        c.odinguard_commands,
        "og_command (created by the map-server or odinguard.sql)"
    );
    assert_eq!(c.logs.len(), probe::LOG_TABLES.len());
    // rAthena's reference schema keeps most tables on MyISAM; the probe must see that.
    for t in ["login", "char", "inventory", "storage", "acc_reg_num"] {
        assert!(
            r.non_transactional.iter().any(|n| n == t),
            "{t} should be MyISAM"
        );
    }
    assert!(
        !r.non_transactional
            .iter()
            .any(|n| n == "mail" || n.starts_with("midgardcp_"))
    );
}

#[tokio::test]
async fn mlr_schema_without_odinguard_is_ready_for_rodex() {
    let Some(r) = report("ragnarok_mlr", DeliveryMode::Rodex).await else {
        return;
    };
    assert!(r.delivery_ready, "{:?}", r.problems);
    assert!(!r.capabilities.odinguard);
}
