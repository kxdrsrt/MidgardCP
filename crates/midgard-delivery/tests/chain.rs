//! The delivery chain against real schemas. Each test gets its own Postgres and MariaDB database.
//! Needs (else the tests return early):
//!   MIDGARD_TEST_PG=postgres://midgard:midgard-dev@127.0.0.1:55432/postgres
//!   MIDGARD_TEST_MARIADB_ROOT=mysql://root:root-dev@127.0.0.1:53306
//!   RATHENA_DIR=/path/to/rathena (for sql-files/main.sql)
//! With MIDGARD_REQUIRE_DB=1 a missing variable fails the test instead of skipping it (use this in CI).

use std::collections::HashMap;
use std::time::Duration;

use midgard_delivery::{self as d, Outcome, Target};
use midgard_rathena::delivery::{
    self as rd, ItemSpec, RecallOutcome, ReceiptState, RodexLimits, WriteOutcome,
};
use midgard_store::escrow;
use rand::Rng;
use sqlx::MySqlPool;
use uuid::Uuid;

mod common;
use common::{Env, var};

#[tokio::test]
async fn rodex_happy_path_and_collection() {
    let Some(env) = Env::new().await else { return };
    let realm = env.realm(20180620).await;
    let id = env.item(501, 10).await;
    let out = d::deliver(
        &env.pg,
        id,
        env.account,
        &realm,
        env.game_account,
        Target::Rodex {
            char_id: env.char_id,
        },
        "Daily reward",
    )
    .await
    .unwrap();
    assert_eq!(out, Outcome::InGame);
    assert_eq!(env.state(id).await, "in_game");
    assert_eq!(
        env.count("SELECT COUNT(*) FROM mail WHERE send_id = 0 AND type = 0 AND status = 0")
            .await,
        1
    );
    assert_eq!(env.count("SELECT COUNT(*) FROM mail_attachments WHERE nameid = 501 AND amount = 10 AND identify = 1 AND unique_id = 0").await, 1);

    // Not collected yet: tracking waits.
    assert_eq!(
        d::track(&env.pg, &Env::realms(&realm), d::DEFAULT_BATCH)
            .await
            .unwrap()
            .waiting,
        1
    );
    // The char-server deletes the attachments when the player collects them.
    sqlx::query("DELETE FROM mail_attachments")
        .execute(&env.my)
        .await
        .unwrap();
    assert_eq!(
        d::track(&env.pg, &Env::realms(&realm), d::DEFAULT_BATCH)
            .await
            .unwrap()
            .received,
        1
    );
    assert_eq!(env.state(id).await, "received");
    env.drop().await;
}

#[tokio::test]
async fn parallel_claims_have_one_winner() {
    let Some(env) = Env::new().await else { return };
    let realm = env.realm(20180620).await;
    let id = env.item(501, 1).await;
    let mut tasks = Vec::new();
    for _ in 0..16 {
        let (pg, realm, account, ga, ch) = (
            env.pg.clone(),
            realm.clone(),
            env.account,
            env.game_account,
            env.char_id,
        );
        tasks.push(tokio::spawn(async move {
            d::deliver(
                &pg,
                id,
                account,
                &realm,
                ga,
                Target::Rodex { char_id: ch },
                "x",
            )
            .await
            .unwrap()
        }));
    }
    let mut in_game = 0;
    for t in tasks {
        if t.await.unwrap() == Outcome::InGame {
            in_game += 1;
        }
    }
    assert_eq!(in_game, 1);
    assert_eq!(env.count("SELECT COUNT(*) FROM mail").await, 1);
    env.drop().await;
}

#[tokio::test]
async fn crash_after_game_commit_is_found_by_reconcile() {
    let Some(env) = Env::new().await else { return };
    let realm = env.realm(20180620).await;
    let id = env.item(502, 1).await;
    let target = Target::Rodex {
        char_id: env.char_id,
    };
    let claimed = d::start(&env.pg, id, env.account, &realm, env.game_account, target)
        .await
        .unwrap()
        .unwrap();
    let w = d::write(
        &realm,
        id,
        claimed.delivery_id,
        env.game_account,
        target,
        &ItemSpec::simple(502, 1),
        "x",
    )
    .await
    .unwrap();
    assert!(matches!(w, WriteOutcome::Written { .. }));
    // Crash: step 3 never runs. The lease runs out.
    escrow::expire_lease_now(&env.pg, id).await.unwrap();
    let r = d::reconcile(&env.pg, &Env::realms(&realm), d::DEFAULT_BATCH)
        .await
        .unwrap();
    assert_eq!(r.found_in_game, 1);
    assert_eq!(env.state(id).await, "in_game");
    assert_eq!(env.count("SELECT COUNT(*) FROM mail").await, 1);
    env.drop().await;
}

#[tokio::test]
async fn paused_worker_cannot_write_after_tombstone_even_to_another_target() {
    let Some(env) = Env::new().await else { return };
    let realm = env.realm(20180620).await;
    let id = env.item(503, 1).await;
    let rodex = Target::Rodex {
        char_id: env.char_id,
    };
    let old = d::start(&env.pg, id, env.account, &realm, env.game_account, rodex)
        .await
        .unwrap()
        .unwrap();
    // The worker pauses before writing; the lease runs out; reconcile voids its delivery id.
    escrow::expire_lease_now(&env.pg, id).await.unwrap();
    assert_eq!(
        d::reconcile(&env.pg, &Env::realms(&realm), d::DEFAULT_BATCH)
            .await
            .unwrap()
            .voided_and_released,
        1
    );
    assert_eq!(env.state(id).await, "pending");

    // The player now picks the courier instead; it is delivered once.
    let out = d::deliver(
        &env.pg,
        id,
        env.account,
        &realm,
        env.game_account,
        Target::Claim,
        "x",
    )
    .await
    .unwrap();
    assert_eq!(out, Outcome::InGame);

    // The paused worker wakes up and tries to write with its old id: refused by the tombstone.
    let late = d::write(
        &realm,
        id,
        old.delivery_id,
        env.game_account,
        rodex,
        &ItemSpec::simple(503, 1),
        "x",
    )
    .await
    .unwrap();
    assert_eq!(late, WriteOutcome::AlreadyExists(ReceiptState::Void));
    assert!(
        !d::complete(&env.pg, id, &old).await.unwrap(),
        "old lease token must not finish"
    );
    assert_eq!(env.count("SELECT COUNT(*) FROM mail").await, 0);
    assert_eq!(
        env.count("SELECT COUNT(*) FROM midgardcp_claim WHERE nameid = 503 AND state = 'open'")
            .await,
        1
    );
    env.drop().await;
}

#[tokio::test]
async fn recall_waits_for_offline_and_never_takes_collected_items() {
    let Some(env) = Env::new().await else { return };
    let realm = env.realm(20180620).await;
    let id = env.item(504, 1).await;
    let target = Target::Rodex {
        char_id: env.char_id,
    };
    assert_eq!(
        d::deliver(
            &env.pg,
            id,
            env.account,
            &realm,
            env.game_account,
            target,
            "x"
        )
        .await
        .unwrap(),
        Outcome::InGame
    );
    let delivery_id = escrow::get(&env.pg, id)
        .await
        .unwrap()
        .unwrap()
        .delivery_id
        .unwrap();

    sqlx::query("UPDATE `char` SET online = 1 WHERE char_id = ?")
        .bind(env.char_id)
        .execute(&env.my)
        .await
        .unwrap();
    assert_eq!(
        d::recall_one(&env.pg, &realm, id, delivery_id)
            .await
            .unwrap(),
        RecallOutcome::RecipientOnline
    );
    assert_eq!(env.count("SELECT COUNT(*) FROM mail").await, 1);

    sqlx::query("UPDATE `char` SET online = 0")
        .execute(&env.my)
        .await
        .unwrap();
    assert_eq!(
        d::recall_one(&env.pg, &realm, id, delivery_id)
            .await
            .unwrap(),
        RecallOutcome::Recalled
    );
    assert_eq!(env.count("SELECT COUNT(*) FROM mail").await, 0);
    assert_eq!(
        env.count("SELECT COUNT(*) FROM mail_attachments").await,
        0,
        "attachments follow the mail (cascade)"
    );
    assert_eq!(env.state(id).await, "pending");

    // Delivered again, collected, then a recall must take nothing.
    assert_eq!(
        d::deliver(
            &env.pg,
            id,
            env.account,
            &realm,
            env.game_account,
            target,
            "x"
        )
        .await
        .unwrap(),
        Outcome::InGame
    );
    let second = escrow::get(&env.pg, id)
        .await
        .unwrap()
        .unwrap()
        .delivery_id
        .unwrap();
    assert_ne!(second, delivery_id, "a new delivery id after a recall");
    sqlx::query("DELETE FROM mail_attachments")
        .execute(&env.my)
        .await
        .unwrap();
    assert_eq!(
        d::recall_one(&env.pg, &realm, id, second).await.unwrap(),
        RecallOutcome::AlreadyReceived
    );
    assert_eq!(env.state(id).await, "received");
    env.drop().await;
}

#[tokio::test]
async fn tracking_recalls_mail_before_rathena_deletes_it() {
    let Some(env) = Env::new().await else { return };
    let realm = env.realm(20180620).await;
    let id = env.item(505, 1).await;
    let target = Target::Rodex {
        char_id: env.char_id,
    };
    assert_eq!(
        d::deliver(
            &env.pg,
            id,
            env.account,
            &realm,
            env.game_account,
            target,
            "x"
        )
        .await
        .unwrap(),
        Outcome::InGame
    );
    // Pretend the mail is 14.5 days old (rAthena deletes server mail after 15 days; margin 1 day).
    sqlx::query("UPDATE mail SET time = UNIX_TIMESTAMP() - 14 * 86400 - 43200")
        .execute(&env.my)
        .await
        .unwrap();
    let r = d::track(&env.pg, &Env::realms(&realm), d::DEFAULT_BATCH)
        .await
        .unwrap();
    assert_eq!(r.recalled, 1);
    assert_eq!(env.state(id).await, "pending");
    assert_eq!(env.count("SELECT COUNT(*) FROM mail").await, 0);
    env.drop().await;
}

#[tokio::test]
async fn refusals_write_nothing_and_return_the_item() {
    let Some(env) = Env::new().await else { return };
    let realm = env.realm(20180620).await;

    // A character of another account.
    let id = env.item(506, 1).await;
    let out = d::deliver(
        &env.pg,
        id,
        env.account,
        &realm,
        env.game_account,
        Target::Rodex {
            char_id: env.other_char,
        },
        "x",
    )
    .await
    .unwrap();
    assert!(
        matches!(out, Outcome::Refused(ref m) if m.contains("does not belong")),
        "{out:?}"
    );
    assert_eq!(env.state(id).await, "pending");

    // A full in-game mailbox (30 minus the reserve of 5).
    for _ in 0..25 {
        sqlx::query("INSERT INTO mail (send_name, send_id, dest_id, title, message, time) VALUES ('p', 1, ?, 't', 'm', UNIX_TIMESTAMP())")
            .bind(env.char_id).execute(&env.my).await.unwrap();
    }
    let out = d::deliver(
        &env.pg,
        id,
        env.account,
        &realm,
        env.game_account,
        Target::Rodex {
            char_id: env.char_id,
        },
        "x",
    )
    .await
    .unwrap();
    assert!(
        matches!(out, Outcome::Refused(ref m) if m.contains("mailbox is full")),
        "{out:?}"
    );
    assert_eq!(env.state(id).await, "pending");

    // Nothing of that was committed in the game database (receipts rolled back too).
    assert_eq!(
        env.count("SELECT COUNT(*) FROM mail WHERE send_id = 0")
            .await,
        0
    );
    assert_eq!(env.count("SELECT COUNT(*) FROM midgardcp_receipt").await, 0);

    // An old client: one attachment per mail.
    let old = env.realm(20140115).await;
    let res = rd::deliver_rodex(
        &old.write,
        &old.caps,
        old.rodex.unwrap(),
        Uuid::now_v7(),
        id,
        env.game_account,
        &rd::RodexMail {
            sender: "s",
            title: "t",
            body: "b",
            char_id: env.char_id,
            items: &[ItemSpec::simple(501, 1), ItemSpec::simple(502, 1)],
        },
    )
    .await;
    assert!(matches!(res, Err(rd::DeliveryError::Invalid(_))));
    env.drop().await;
}

/// The narrow `midgard_rw` user (companion/sql/grants.sql) must be enough for every delivery operation.
/// Uses the shared dev databases; needs MIDGARD_TEST_MARIADB_ROOT and MIDGARD_TEST_MARIADB_RW
/// (mysql://midgard_rw:rw-dev@127.0.0.1:53306).
#[tokio::test]
async fn write_user_grants_are_sufficient() {
    let (Some(root_url), Some(rw_url)) = (
        var("MIDGARD_TEST_MARIADB_ROOT"),
        var("MIDGARD_TEST_MARIADB_RW"),
    ) else {
        return;
    };
    for db in ["ragnarok_hr", "ragnarok_mlr"] {
        let root = MySqlPool::connect(&format!("{root_url}/{db}"))
            .await
            .unwrap();
        let rw = MySqlPool::connect(&format!("{rw_url}/{db}")).await.unwrap();
        let userid = format!("g{:06x}", rand::rng().random::<u32>() & 0xffffff);
        let account = sqlx::query("INSERT INTO `login` (`userid`, `user_pass`, `sex`, `email`) VALUES (?, 'x', 'M', 'a@b.c')")
            .bind(&userid).execute(&root).await.unwrap().last_insert_id() as u32;
        let char_id =
            sqlx::query("INSERT INTO `char` (`account_id`, `char_num`, `name`) VALUES (?, 0, ?)")
                .bind(account)
                .bind(&userid)
                .execute(&root)
                .await
                .unwrap()
                .last_insert_id() as u32;
        let caps = midgard_rathena::probe::probe(db, &rw, &rw, Default::default(), Some(20180620))
            .await
            .unwrap()
            .capabilities;

        let rodex_id = Uuid::now_v7();
        let mail = rd::RodexMail {
            sender: "MidgardCP",
            title: "t",
            body: "b",
            char_id,
            items: &[ItemSpec::simple(501, 1)],
        };
        let w = rd::deliver_rodex(
            &rw,
            &caps,
            RodexLimits::for_packetver(20180620),
            rodex_id,
            Uuid::now_v7(),
            account,
            &mail,
        )
        .await
        .unwrap();
        assert!(matches!(w, WriteOutcome::Written { .. }), "{db}");
        assert!(matches!(
            rd::track(&rw, rodex_id, 15).await.unwrap(),
            rd::Tracked::InGame { .. }
        ));
        assert_eq!(
            rd::recall(&rw, rodex_id).await.unwrap(),
            RecallOutcome::Recalled,
            "{db}"
        );

        let claim_id = Uuid::now_v7();
        rd::deliver_claim(
            &rw,
            &caps,
            claim_id,
            Uuid::now_v7(),
            account,
            "t",
            &[ItemSpec::simple(501, 1)],
        )
        .await
        .unwrap();
        assert_eq!(
            rd::recall(&rw, claim_id).await.unwrap(),
            RecallOutcome::Recalled,
            "{db}"
        );
        assert_eq!(
            rd::tombstone(&rw, Uuid::now_v7()).await.unwrap(),
            rd::TombstoneOutcome::Voided
        );

        for sql in [
            "DELETE FROM midgardcp_claim WHERE account_id = ?",
            "DELETE FROM midgardcp_receipt WHERE account_id = ? OR account_id = 0",
            "DELETE FROM `char` WHERE account_id = ?",
            "DELETE FROM `login` WHERE account_id = ?",
        ] {
            sqlx::query(sql).bind(account).execute(&root).await.unwrap();
        }
    }
}

#[tokio::test]
async fn vanished_mail_is_received_only_before_expiry() {
    let Some(env) = Env::new().await else { return };
    let realm = env.realm(20180620).await;
    let target = Target::Rodex {
        char_id: env.char_id,
    };

    // Collected and deleted by the player (only possible after collecting): received.
    let a = env.item(507, 1).await;
    assert_eq!(
        d::deliver(
            &env.pg,
            a,
            env.account,
            &realm,
            env.game_account,
            target,
            "x"
        )
        .await
        .unwrap(),
        Outcome::InGame
    );
    sqlx::query("DELETE FROM mail")
        .execute(&env.my)
        .await
        .unwrap();
    assert_eq!(
        d::track(&env.pg, &Env::realms(&realm), d::DEFAULT_BATCH)
            .await
            .unwrap()
            .received,
        1
    );
    assert_eq!(env.state(a).await, "received");

    // Gone after the expiry date: rAthena may have deleted it with the items, so a person has to look.
    let b = env.item(508, 1).await;
    assert_eq!(
        d::deliver(
            &env.pg,
            b,
            env.account,
            &realm,
            env.game_account,
            target,
            "x"
        )
        .await
        .unwrap(),
        Outcome::InGame
    );
    sqlx::query("UPDATE midgardcp_receipt SET created_at = NOW() - INTERVAL 16 DAY")
        .execute(&env.my)
        .await
        .unwrap();
    sqlx::query("DELETE FROM mail")
        .execute(&env.my)
        .await
        .unwrap();
    let r = d::track(&env.pg, &Env::realms(&realm), d::DEFAULT_BATCH)
        .await
        .unwrap();
    assert_eq!((r.needs_review, r.received), (1, 0));
    assert_eq!(env.state(b).await, "needs_review");

    // The character was deleted (rAthena deletes its mail too).
    let c = env.item(509, 1).await;
    assert_eq!(
        d::deliver(
            &env.pg,
            c,
            env.account,
            &realm,
            env.game_account,
            target,
            "x"
        )
        .await
        .unwrap(),
        Outcome::InGame
    );
    sqlx::query("DELETE FROM mail")
        .execute(&env.my)
        .await
        .unwrap();
    sqlx::query("DELETE FROM `char` WHERE char_id = ?")
        .bind(env.char_id)
        .execute(&env.my)
        .await
        .unwrap();
    assert_eq!(
        d::track(&env.pg, &Env::realms(&realm), d::DEFAULT_BATCH)
            .await
            .unwrap()
            .needs_review,
        1
    );
    assert_eq!(env.state(c).await, "needs_review");
    env.drop().await;
}

#[tokio::test]
async fn amounts_above_max_amount_are_refused() {
    let Some(env) = Env::new().await else { return };
    let realm = env.realm(20180620).await;
    for (target, amount) in [
        (
            Target::Rodex {
                char_id: env.char_id,
            },
            30_001,
        ),
        (Target::Claim, 65_537),
    ] {
        let id = env.item(501, amount).await;
        let out = d::deliver(
            &env.pg,
            id,
            env.account,
            &realm,
            env.game_account,
            target,
            "x",
        )
        .await
        .unwrap();
        assert!(
            matches!(out, Outcome::Refused(ref m) if m.contains("amount")),
            "{out:?}"
        );
    }
    assert_eq!(env.count("SELECT COUNT(*) FROM midgardcp_receipt").await, 0);
    env.drop().await;
}

#[tokio::test]
async fn long_waiting_claims_do_not_starve_rodex_tracking() {
    let Some(env) = Env::new().await else { return };
    let realm = env.realm(20180620).await;
    // Three courier claims that nobody picks up (they never expire) ...
    for n in 0..3 {
        let id = env.item(510 + n, 1).await;
        assert_eq!(
            d::deliver(
                &env.pg,
                id,
                env.account,
                &realm,
                env.game_account,
                Target::Claim,
                "x"
            )
            .await
            .unwrap(),
            Outcome::InGame
        );
    }
    // ... and one RODEX mail that is about to expire, delivered last.
    let mail = env.item(520, 1).await;
    let target = Target::Rodex {
        char_id: env.char_id,
    };
    assert_eq!(
        d::deliver(
            &env.pg,
            mail,
            env.account,
            &realm,
            env.game_account,
            target,
            "x"
        )
        .await
        .unwrap(),
        Outcome::InGame
    );
    sqlx::query("UPDATE mail SET time = UNIX_TIMESTAMP() - 14 * 86400 - 43200")
        .execute(&env.my)
        .await
        .unwrap();

    let mut recalled = 0;
    for _ in 0..3 {
        recalled += d::track(&env.pg, &Env::realms(&realm), 2)
            .await
            .unwrap()
            .recalled;
    }
    assert_eq!(recalled, 1, "a batch of 2 must still reach the 4th row");
    assert_eq!(env.state(mail).await, "pending");
    env.drop().await;
}

#[tokio::test]
async fn one_unreachable_realm_does_not_stop_tracking() {
    let Some(env) = Env::new().await else { return };
    let realm = env.realm(20180620).await;
    let id = env.item(530, 1).await;
    assert_eq!(
        d::deliver(
            &env.pg,
            id,
            env.account,
            &realm,
            env.game_account,
            Target::Claim,
            "x"
        )
        .await
        .unwrap(),
        Outcome::InGame
    );
    sqlx::query("UPDATE midgardcp_claim SET state = 'claimed'")
        .execute(&env.my)
        .await
        .unwrap();

    // An in-game row of a realm whose database is down, ordered before the good one.
    let mut dead = realm.clone();
    dead.id = "dead".into();
    dead.write = sqlx::mysql::MySqlPoolOptions::new()
        .acquire_timeout(Duration::from_millis(300))
        .connect_lazy("mysql://x:x@127.0.0.1:9/x")
        .unwrap();
    let ghost = env.item(531, 1).await;
    sqlx::query("UPDATE escrow_item SET state = 'in_game', realm_id = 'dead', target = 'claim', delivery_id = $2, checked_at = NULL, updated_at = now() - interval '1 day' WHERE id = $1")
        .bind(ghost).bind(Uuid::now_v7()).execute(&env.pg).await.unwrap();
    let realms = HashMap::from([(realm.id.clone(), realm.clone()), (dead.id.clone(), dead)]);

    let r = d::track(&env.pg, &realms, d::DEFAULT_BATCH).await.unwrap();
    assert_eq!((r.errors, r.received), (1, 1));
    assert_eq!(env.state(id).await, "received");
    env.drop().await;
}

#[tokio::test]
async fn receipt_marked_received_before_a_crash_settles_as_received() {
    let Some(env) = Env::new().await else { return };
    let realm = env.realm(20180620).await;
    let id = env.item(540, 1).await;
    let target = Target::Rodex {
        char_id: env.char_id,
    };
    assert_eq!(
        d::deliver(
            &env.pg,
            id,
            env.account,
            &realm,
            env.game_account,
            target,
            "x"
        )
        .await
        .unwrap(),
        Outcome::InGame
    );
    // mark_received ran in MariaDB, then the process died before Postgres was updated.
    sqlx::query("UPDATE midgardcp_receipt SET state = 'received'")
        .execute(&env.my)
        .await
        .unwrap();
    assert_eq!(
        d::track(&env.pg, &Env::realms(&realm), d::DEFAULT_BATCH)
            .await
            .unwrap()
            .received,
        1
    );
    assert_eq!(env.state(id).await, "received");
    env.drop().await;
}
