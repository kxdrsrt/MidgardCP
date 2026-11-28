//! M6 acceptance (docs/10-roadmap.md): the delivery chain under fault injection. Every run puts one web inbox item
//! through concurrent actors with random timing against the real rAthena schema:
//!
//! - workers deliver it (RODEX or courier); some are killed at a random moment (the future is dropped mid-flight,
//!   also while a commit is on the wire), some pause between claim, write and finish and wake up late;
//! - the reconciler forces the lease to run out and fences abandoned deliveries;
//! - the tracker follows the item in the game;
//! - the player logs in and out, collects RODEX attachments the way the char-server does (read, hand out, delete)
//!   and uses the courier NPC's conditional UPDATE;
//! - staff and the player recall it (realm switch) or revoke it.
//!
//! Afterwards the system settles (reconcile + track) and every run must hold: at most one copy reached the game
//! (collected + still waiting), and the inbox state tells the truth: `pending`/`revoked` = nothing in the game,
//! `in_game` = exactly one waiting copy, `received` = collected once, never stuck in `delivering`. Unclear cases may
//! end as `needs_review` (counted), never as a silent loss or a duplicate.
//!
//! `MIDGARD_CHAOS_RUNS` (default 250; the M6 acceptance is 1000) and `MIDGARD_CHAOS_SEED` (default: from the clock,
//! printed with every failure) control it.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use common::Env;
use midgard_delivery::{self as d, Realm, Target};
use midgard_rathena::delivery::{ItemSpec, RecallOutcome};
use midgard_store::escrow;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use uuid::Uuid;

#[derive(Clone)]
struct Run {
    env: Arc<Env>,
    realm: Realm,
    item: Uuid,
    /// Copies the player received in the game (the test's model of the char-server and the NPC).
    collected: Arc<AtomicI64>,
    /// Futures dropped mid-flight.
    killed: Arc<AtomicI64>,
}

async fn jitter(rng: &mut StdRng, max_ms: u64) {
    let us = rng.random_range(0..=max_ms * 1000);
    tokio::time::sleep(Duration::from_micros(us)).await;
}

/// Runs `f`, but with probability `p` drops it after a random 0–`max_ms` ms: a process killed at that moment.
async fn maybe_kill<F: Future>(rng: &mut StdRng, run: &Run, p: f64, max_ms: u64, f: F) {
    if rng.random_bool(p) {
        let after = Duration::from_micros(rng.random_range(0..=max_ms * 1000));
        if tokio::time::timeout(after, f).await.is_err() {
            run.killed.fetch_add(1, Ordering::Relaxed);
        }
    } else {
        f.await;
    }
}

fn target(rng: &mut StdRng, env: &Env) -> Target {
    if rng.random_bool(0.5) {
        Target::Rodex {
            char_id: env.char_id,
        }
    } else {
        Target::Claim
    }
}

async fn worker(run: Run, mut rng: StdRng) {
    let env = &run.env;
    for _ in 0..rng.random_range(1..=3) {
        jitter(&mut rng, 3).await;
        let t = target(&mut rng, env);
        if rng.random_bool(0.6) {
            let f = d::deliver(
                &env.pg,
                run.item,
                env.account,
                &run.realm,
                env.game_account,
                t,
                "Chaos",
            );
            maybe_kill(&mut rng, &run, 0.4, 8, async {
                let _ = f.await;
            })
            .await;
        } else {
            // Step by step, with pauses (a stalled worker) and a crash after any step.
            let Ok(Some(claimed)) = d::start(
                &env.pg,
                run.item,
                env.account,
                &run.realm,
                env.game_account,
                t,
            )
            .await
            else {
                continue;
            };
            if rng.random_bool(0.2) {
                run.killed.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            jitter(&mut rng, 12).await;
            let item = ItemSpec::simple(501, 1);
            let w = d::write(
                &run.realm,
                run.item,
                claimed.delivery_id,
                env.game_account,
                t,
                &item,
                "Chaos",
            );
            let mut written = false;
            maybe_kill(&mut rng, &run, 0.3, 4, async {
                written = matches!(
                    w.await,
                    Ok(midgard_rathena::delivery::WriteOutcome::Written { .. })
                );
            })
            .await;
            if !written || rng.random_bool(0.2) {
                continue;
            }
            jitter(&mut rng, 12).await;
            let _ = d::complete(&env.pg, run.item, &claimed).await;
        }
    }
}

async fn reconciler(run: Run, mut rng: StdRng) {
    let realms = Env::realms(&run.realm);
    for _ in 0..rng.random_range(2..=6) {
        jitter(&mut rng, 6).await;
        // As if the lease had run out: whoever holds it now is treated as dead or stalled.
        let _ = escrow::expire_lease_now(&run.env.pg, run.item).await;
        maybe_kill(&mut rng, &run, 0.2, 4, async {
            let _ = d::reconcile(&run.env.pg, &realms, d::DEFAULT_BATCH).await;
        })
        .await;
    }
}

async fn tracker(run: Run, mut rng: StdRng) {
    let realms = Env::realms(&run.realm);
    for _ in 0..rng.random_range(1..=4) {
        jitter(&mut rng, 8).await;
        maybe_kill(&mut rng, &run, 0.2, 4, async {
            let _ = d::track(&run.env.pg, &realms, d::DEFAULT_BATCH).await;
        })
        .await;
    }
}

async fn set_online(run: &Run, online: bool) {
    let _ = sqlx::query("UPDATE `char` SET `online` = ? WHERE `char_id` = ?")
        .bind(online)
        .bind(run.env.char_id)
        .execute(&run.env.my)
        .await;
}

async fn player(run: Run, mut rng: StdRng) {
    let env = &run.env;
    for _ in 0..rng.random_range(1..=3) {
        jitter(&mut rng, 6).await;
        set_online(&run, true).await;
        jitter(&mut rng, 2).await;
        // RODEX, as the char-server does it (int_mail.cpp mapif_Mail_getattach): read the attachments without a lock,
        // hand them out, delete them afterwards.
        let mail: Option<u64> = sqlx::query_scalar(
            "SELECT a.`id` FROM `mail_attachments` a JOIN `midgardcp_receipt` r ON r.`mail_id` = a.`id` \
             JOIN `mail` m ON m.`id` = a.`id` WHERE r.`escrow_item_id` = ? AND m.`dest_id` = ? LIMIT 1",
        )
        .bind(run.item)
        .bind(env.char_id)
        .fetch_optional(&env.my)
        .await
        .ok()
        .flatten();
        if let Some(mail) = mail {
            jitter(&mut rng, 2).await;
            run.collected.fetch_add(1, Ordering::Relaxed);
            let _ = sqlx::query("DELETE FROM `mail_attachments` WHERE `id` = ?")
                .bind(mail)
                .execute(&env.my)
                .await;
        }
        // The courier NPC: one conditional UPDATE per row; the item is handed out only if it changed the row.
        let ids: Vec<u64> = sqlx::query_scalar(
            "SELECT c.`id` FROM `midgardcp_claim` c JOIN `midgardcp_receipt` r ON r.`delivery_id` = c.`delivery_id` \
             WHERE r.`escrow_item_id` = ? AND c.`account_id` = ? AND c.`state` = 'open'",
        )
        .bind(run.item)
        .bind(env.game_account)
        .fetch_all(&env.my)
        .await
        .unwrap_or_default();
        for id in ids {
            let n = sqlx::query(
                "UPDATE `midgardcp_claim` SET `state` = 'claimed', `claimed_char_id` = ?, `claimed_at` = NOW() \
                 WHERE `id` = ? AND `state` = 'open'",
            )
            .bind(env.char_id)
            .bind(id)
            .execute(&env.my)
            .await
            .map(|r| r.rows_affected())
            .unwrap_or(0);
            run.collected.fetch_add(n as i64, Ordering::Relaxed);
        }
        jitter(&mut rng, 3).await;
        set_online(&run, false).await;
    }
}

/// Staff revoke and the player's realm switch: recall what waits in the game, maybe revoke what is pending.
async fn recaller(run: Run, mut rng: StdRng) {
    for _ in 0..rng.random_range(1..=2) {
        jitter(&mut rng, 10).await;
        let Ok(Some(row)) = escrow::get(&run.env.pg, run.item).await else {
            continue;
        };
        let mut pending = row.state == "pending";
        if row.state == "in_game"
            && let Some(delivery_id) = row.delivery_id
            && let Ok(RecallOutcome::Recalled) =
                d::recall_one(&run.env.pg, &run.realm, run.item, delivery_id).await
        {
            pending = true;
        }
        if pending && rng.random_bool(0.3) {
            let _ = escrow::revoke(&run.env.pg, run.item, run.env.account, "chaos").await;
        }
    }
}

struct Verdict {
    state: String,
    available: i64,
    collected: i64,
}

async fn settle_and_check(run: &Run) -> Verdict {
    let env = &run.env;
    set_online(run, false).await;
    let realms = Env::realms(&run.realm);
    for _ in 0..3 {
        escrow::expire_lease_now(&env.pg, run.item).await.unwrap();
        d::reconcile(&env.pg, &realms, d::DEFAULT_BATCH)
            .await
            .unwrap();
        d::track(&env.pg, &realms, d::DEFAULT_BATCH).await.unwrap();
    }
    let state = env.state(run.item).await;
    let rodex: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM `mail_attachments` a JOIN `midgardcp_receipt` r ON r.`mail_id` = a.`id` \
         WHERE r.`escrow_item_id` = ?",
    )
    .bind(run.item)
    .fetch_one(&env.my)
    .await
    .unwrap();
    let claims: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM `midgardcp_claim` c JOIN `midgardcp_receipt` r ON r.`delivery_id` = c.`delivery_id` \
         WHERE r.`escrow_item_id` = ? AND c.`state` = 'open'",
    )
    .bind(run.item)
    .fetch_one(&env.my)
    .await
    .unwrap();
    Verdict {
        state,
        available: rodex + claims,
        collected: run.collected.load(Ordering::Relaxed),
    }
}

fn env_u64(name: &str) -> Option<u64> {
    std::env::var(name).ok().and_then(|v| v.parse().ok())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn deliveries_never_duplicate_or_lose_silently() {
    let Some(env) = Env::new().await else { return };
    let env = Arc::new(env);
    let runs = env_u64("MIDGARD_CHAOS_RUNS").unwrap_or(250);
    let seed = env_u64("MIDGARD_CHAOS_SEED").unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    });
    let mut base = env.realm(20180620).await;
    // The pool the faults hit is built like production's (midgard_rathena::pool), with a short server idle limit, so
    // connections wedged by a killed query come back within seconds.
    let realm_pool = midgard_rathena::pool::pool_options(Duration::from_secs(2))
        .max_connections(10)
        .connect(&env.my_url)
        .await
        .unwrap();
    base.write = realm_pool.clone();
    let started = Instant::now();
    let mut states: BTreeMap<String, u64> = BTreeMap::new();
    let mut killed = 0;
    let mut failures = Vec::new();
    for n in 0..runs {
        let mut rng = StdRng::seed_from_u64(seed.wrapping_add(n));
        // A realm id per run keeps reconcile and track to this run's rows.
        let mut realm = base.clone();
        realm.id = format!("chaos{n}");
        let run = Run {
            env: env.clone(),
            realm,
            item: env.item(501, 1).await,
            collected: Arc::default(),
            killed: Arc::default(),
        };
        let workers = rng.random_range(2..=4);
        let with_recaller = rng.random_bool(0.5);
        let mut child = || StdRng::seed_from_u64(rng.random());
        let mut actors: Vec<(&str, tokio::task::JoinHandle<()>)> = Vec::new();
        for _ in 0..workers {
            actors.push(("worker", tokio::spawn(worker(run.clone(), child()))));
        }
        actors.push(("reconciler", tokio::spawn(reconciler(run.clone(), child()))));
        actors.push(("tracker", tokio::spawn(tracker(run.clone(), child()))));
        actors.push(("player", tokio::spawn(player(run.clone(), child()))));
        if with_recaller {
            actors.push(("recaller", tokio::spawn(recaller(run.clone(), child()))));
        }
        for (name, a) in actors {
            // A hang is a finding too (a cancelled query must not leave a pooled connection stuck).
            match tokio::time::timeout(Duration::from_secs(20), a).await {
                Ok(r) => r.unwrap(),
                Err(_) => {
                    let trx: Vec<(String, String, Option<String>)> = sqlx::query_as(
                        "SELECT CAST(t.trx_state AS CHAR), CAST(p.command AS CHAR), CAST(t.trx_query AS CHAR) \
                         FROM information_schema.innodb_trx t \
                         LEFT JOIN information_schema.processlist p ON p.id = t.trx_mysql_thread_id",
                    )
                    .fetch_all(&env.my_admin)
                    .await
                    .unwrap_or_default();
                    panic!(
                        "run {n} (seed {}): {name} hangs; pool size {} idle {}; open transactions {trx:?}",
                        seed.wrapping_add(n),
                        env.my.size(),
                        env.my.num_idle()
                    )
                }
            }
        }
        // Killed futures may leave connections mid-transaction; give the pools a moment to roll them back.
        tokio::time::sleep(Duration::from_millis(5)).await;
        let v = settle_and_check(&run).await;
        killed += run.killed.load(Ordering::Relaxed);
        let copies = v.available + v.collected;
        let ok = copies <= 1
            && match v.state.as_str() {
                "pending" | "revoked" => copies == 0,
                "in_game" => v.available == 1 && v.collected == 0,
                "received" => v.collected == 1 && v.available == 0,
                "needs_review" => true,
                _ => false,
            };
        if !ok {
            let row = escrow::get(&env.pg, run.item).await.unwrap().unwrap();
            let receipts: Vec<(Vec<u8>, String, Option<u64>)> = sqlx::query_as(
                "SELECT `delivery_id`, CAST(`state` AS CHAR), `mail_id` FROM `midgardcp_receipt` \
                 WHERE `escrow_item_id` = ? ORDER BY `created_at`",
            )
            .bind(run.item)
            .fetch_all(&env.my)
            .await
            .unwrap();
            let receipts: Vec<String> = receipts
                .into_iter()
                .map(|(id, st, mail)| {
                    format!(
                        "{}={st}{}",
                        Uuid::from_slice(&id).unwrap(),
                        mail.map(|m| format!(" mail {m}")).unwrap_or_default()
                    )
                })
                .collect();
            let log: Vec<(Uuid, String, Option<String>)> = sqlx::query_as(
                "SELECT delivery_id, result, detail FROM delivery_attempt WHERE escrow_item_id = $1 ORDER BY id",
            )
            .bind(run.item)
            .fetch_all(&env.pg)
            .await
            .unwrap_or_default();
            failures.push(format!(
                "run {n} (seed {}): state {} with {} waiting and {} collected; escrow delivery {:?} target {:?}; \
                 receipts {receipts:?}; log {log:?}",
                seed.wrapping_add(n),
                v.state,
                v.available,
                v.collected,
                row.delivery_id,
                row.target,
            ));
        }
        *states.entry(v.state).or_default() += 1;
    }
    // Nothing in the game without a receipt (a write outside the fenced transaction would show up here).
    let orphans: i64 = env
        .count(
            "SELECT (SELECT COUNT(*) FROM `mail` m WHERE NOT EXISTS \
               (SELECT 1 FROM `midgardcp_receipt` r WHERE r.`mail_id` = m.`id`)) + \
             (SELECT COUNT(*) FROM `midgardcp_claim` c WHERE NOT EXISTS \
               (SELECT 1 FROM `midgardcp_receipt` r WHERE r.`delivery_id` = c.`delivery_id`))",
        )
        .await;
    eprintln!(
        "chaos: {runs} runs, seed {seed}, {:.1} s, {killed} kills, final states {states:?}",
        started.elapsed().as_secs_f64()
    );
    assert_eq!(orphans, 0, "rows in the game without a receipt");
    assert!(
        failures.is_empty(),
        "{} of {runs} runs broke:\n{}",
        failures.len(),
        failures.join("\n")
    );
    // Killed queries must not cost pool slots for good: after the server idle limit every slot is usable again.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut held = Vec::new();
    for i in 0..10 {
        match tokio::time::timeout(Duration::from_secs(5), realm_pool.acquire()).await {
            Ok(Ok(c)) => held.push(c),
            other => panic!("pool slot {i} of 10 lost after the runs: {other:?}"),
        }
    }
    drop(held);
    realm_pool.close().await;
    let env = Arc::try_unwrap(env).ok().unwrap();
    env.drop().await;
}

/// The mechanism behind the worst chaos finding, made deterministic: a future dropped while `BEGIN` was on the wire
/// leaves a transaction sqlx does not know about. The next writer on that pooled connection must still commit for
/// real (a tombstone that is reported but rolled back later lets a late worker deliver a second copy).
#[tokio::test]
async fn a_hidden_transaction_does_not_swallow_the_next_write() {
    let Some(env) = Env::new().await else { return };

    // MidgardCP's own database.
    let pg = midgard_store::pool_options()
        .max_connections(1)
        .connect(&env.pg_url)
        .await
        .unwrap();
    let mut conn = pg.acquire().await.unwrap();
    sqlx::query("BEGIN").execute(&mut *conn).await.unwrap();
    drop(conn);
    sqlx::query("UPDATE account SET display_name = 'committed' WHERE id = $1")
        .bind(env.account)
        .execute(&pg)
        .await
        .unwrap();
    let seen: String = sqlx::query_scalar("SELECT display_name FROM account WHERE id = $1")
        .bind(env.account)
        .fetch_one(&env.pg)
        .await
        .unwrap();
    assert_eq!(
        seen, "committed",
        "Postgres write ran inside the hidden transaction"
    );
    pg.close().await;

    // A realm database: the delivery tombstone.
    let my = midgard_rathena::pool::pool_options(Duration::from_secs(60))
        .max_connections(1)
        .connect(&env.my_url)
        .await
        .unwrap();
    let mut conn = my.acquire().await.unwrap();
    sqlx::query("BEGIN").execute(&mut *conn).await.unwrap();
    drop(conn);
    let delivery = Uuid::now_v7();
    assert_eq!(
        midgard_rathena::delivery::tombstone(&my, delivery)
            .await
            .unwrap(),
        midgard_rathena::delivery::TombstoneOutcome::Voided
    );
    let visible: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM `midgardcp_receipt` WHERE `delivery_id` = ?")
            .bind(delivery)
            .fetch_one(&env.my)
            .await
            .unwrap();
    assert_eq!(
        visible, 1,
        "the tombstone ran inside the hidden transaction"
    );
    my.close().await;
    env.drop().await;
}
