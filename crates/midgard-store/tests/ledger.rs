//! Ledger and attendance against a real PostgreSQL (`MIDGARD_TEST_PG`): parallel postings, idempotency,
//! append-only rows, parallel claims, parallel vote callbacks.

use midgard_store::attendance::{self, Claimed, Reward};
use midgard_store::escrow;
use midgard_store::ledger::{self, Posted, Posting};
use midgard_store::vote::{self, Callback, Outcome};
use rand::Rng;
use sqlx::{AssertSqlSafe, PgPool};
use time::macros::date;
use uuid::Uuid;

fn var(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(v) => Some(v),
        Err(_) if std::env::var("MIDGARD_REQUIRE_DB").is_ok_and(|v| v == "1") => {
            panic!("{name} is not set but MIDGARD_REQUIRE_DB=1")
        }
        Err(_) => None,
    }
}

async fn db() -> Option<(PgPool, PgPool, String)> {
    let url = var("MIDGARD_TEST_PG")?;
    let name = format!("mcp_ledger_{:08x}", rand::rng().random::<u32>());
    let admin = PgPool::connect(&url).await.unwrap();
    sqlx::query(AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&admin)
        .await
        .unwrap();
    let base = url.rsplit_once('/').unwrap().0;
    let pg = PgPool::connect(&format!("{base}/{name}")).await.unwrap();
    midgard_store::migrate(&pg).await.unwrap();
    Some((pg, admin, name))
}

async fn drop_db(pg: PgPool, admin: PgPool, name: String) {
    pg.close().await;
    let _ = sqlx::query(AssertSqlSafe(format!("DROP DATABASE {name} WITH (FORCE)")))
        .execute(&admin)
        .await;
}

fn posting(account_id: Uuid, amount: i64, key: Option<&str>) -> Posting<'_> {
    Posting {
        account_id,
        currency: "event_points",
        amount,
        reason: "test",
        ref_type: None,
        ref_id: None,
        idem_key: key,
        created_by: None,
    }
}

#[tokio::test]
async fn ledger_parallel_debits_idempotency_and_append_only() {
    let Some((pg, admin, name)) = db().await else {
        return;
    };
    let a = escrow::create_account(&pg, "a@example.org", "A")
        .await
        .unwrap();
    assert!(matches!(
        ledger::post(&pg, &posting(a, 100, Some("seed")))
            .await
            .unwrap(),
        Posted::Booked { balance: 100, .. }
    ));
    assert_eq!(
        ledger::post(&pg, &posting(a, 100, Some("seed")))
            .await
            .unwrap(),
        Posted::Duplicate
    );

    // 40 parallel debits of 10 from 100: exactly 10 go through, the balance never goes below 0.
    let tasks: Vec<_> = (0..40)
        .map(|_| {
            let pg = pg.clone();
            tokio::spawn(async move { ledger::post(&pg, &posting(a, -10, None)).await.unwrap() })
        })
        .collect();
    let mut booked = 0;
    for t in tasks {
        match t.await.unwrap() {
            Posted::Booked { .. } => booked += 1,
            Posted::Insufficient { balance } => assert_eq!(balance, 0),
            Posted::Duplicate => panic!("no key"),
        }
    }
    assert_eq!(booked, 10);

    // The same key in parallel: booked once.
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let pg = pg.clone();
            tokio::spawn(async move {
                ledger::post(&pg, &posting(a, 7, Some("vote:42")))
                    .await
                    .unwrap()
            })
        })
        .collect();
    let mut once = 0;
    for t in tasks {
        if matches!(t.await.unwrap(), Posted::Booked { .. }) {
            once += 1;
        }
    }
    assert_eq!(once, 1);
    assert_eq!(
        ledger::balances(&pg, a).await.unwrap(),
        [("event_points".to_string(), 7)]
    );
    assert!(ledger::mismatches(&pg).await.unwrap().is_empty());

    for sql in [
        "UPDATE ledger_entry SET amount = 1000",
        "DELETE FROM ledger_entry",
    ] {
        let e = sqlx::query(sql).execute(&pg).await.unwrap_err();
        assert!(e.to_string().contains("append-only"), "{e}");
    }
    // A tampered cache shows up.
    sqlx::query("UPDATE wallet SET balance = 500")
        .execute(&pg)
        .await
        .unwrap();
    assert_eq!(ledger::mismatches(&pg).await.unwrap().len(), 1);
    drop_db(pg, admin, name).await;
}

#[tokio::test]
async fn attendance_once_per_day_and_calendar_steps() {
    let Some((pg, admin, name)) = db().await else {
        return;
    };
    let a = escrow::create_account(&pg, "a@example.org", "A")
        .await
        .unwrap();
    let calendar = [
        Reward::Item {
            nameid: 501,
            amount: 2,
        },
        Reward::Points {
            currency: "event_points".into(),
            amount: 5,
        },
    ];
    let day1 = date!(2026 - 11 - 26);

    // 20 parallel claims for one day: one pays.
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let pg = pg.clone();
            let calendar = calendar.clone();
            tokio::spawn(async move {
                attendance::claim(&pg, a, day1, &calendar, false)
                    .await
                    .unwrap()
            })
        })
        .collect();
    let mut paid = 0;
    for t in tasks {
        if let Claimed::Paid { streak, step, .. } = t.await.unwrap() {
            assert_eq!((streak, step), (1, 0));
            paid += 1;
        }
    }
    assert_eq!(paid, 1);
    let inbox = escrow::list_for_account(&pg, a).await.unwrap();
    assert_eq!((inbox.len(), inbox[0].source.as_str()), (1, "attendance"));

    // Next day: step 2 pays points; a missed day keeps progress (wraps to step 1) unless reset_on_miss.
    let day2 = date!(2026 - 11 - 27);
    assert_eq!(
        attendance::claim(&pg, a, day2, &calendar, false)
            .await
            .unwrap(),
        Claimed::Paid {
            streak: 2,
            step: 1,
            reward: calendar[1].clone()
        }
    );
    assert_eq!(
        ledger::balances(&pg, a).await.unwrap(),
        [("event_points".to_string(), 5)]
    );
    let day4 = date!(2026 - 11 - 29);
    let (last, total) = attendance::progress(&pg, a).await.unwrap();
    assert_eq!(
        attendance::next_step(last.as_ref(), total, day4, 2, false),
        (1, 0)
    );
    assert_eq!(
        attendance::next_step(last.as_ref(), total, day4, 3, false),
        (1, 2)
    );
    assert_eq!(
        attendance::next_step(last.as_ref(), total, day4, 3, true),
        (1, 0)
    );
    // An earlier day cannot be claimed after a later one.
    assert_eq!(
        attendance::claim(&pg, a, day1, &calendar, false)
            .await
            .unwrap(),
        Claimed::AlreadyClaimed
    );
    drop_db(pg, admin, name).await;
}

#[tokio::test]
async fn vote_callbacks_once_per_cooldown() {
    let Some((pg, admin, name)) = db().await else {
        return;
    };
    let a = escrow::create_account(&pg, "a@example.org", "A")
        .await
        .unwrap();
    let token = vote::token_for(&pg, a).await.unwrap();
    assert_eq!(token, vote::token_for(&pg, a).await.unwrap(), "stable");
    assert!(
        token.len() == 12
            && token
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    );
    let reward = Reward::Points {
        currency: "vote_points".into(),
        amount: 3,
    };
    let cb = |voter: &'static str, counted: Result<(), &'static str>, secs: u64| Callback {
        site_id: "topg",
        voter,
        voter_ip: Some("1.2.3.4"),
        source_ip: Some("145.239.130.28"),
        counted,
        cooldown: std::time::Duration::from_secs(secs),
        reward: &reward,
    };
    let lower: &'static str = Box::leak(token.to_lowercase().into_boxed_str());

    // TopG retries and parallel calls: one credit within the cooldown (the token is matched case-insensitively).
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let pg = pg.clone();
            let reward = reward.clone();
            tokio::spawn(async move {
                vote::record(
                    &pg,
                    &Callback {
                        site_id: "topg",
                        voter: lower,
                        voter_ip: None,
                        source_ip: None,
                        counted: Ok(()),
                        cooldown: std::time::Duration::from_secs(12 * 3600),
                        reward: &reward,
                    },
                )
                .await
                .unwrap()
            })
        })
        .collect();
    let mut credited = 0;
    for t in tasks {
        match t.await.unwrap() {
            Outcome::Credited => credited += 1,
            Outcome::Cooldown => {}
            o => panic!("{o:?}"),
        }
    }
    assert_eq!(credited, 1);
    assert_eq!(
        ledger::balances(&pg, a).await.unwrap(),
        [("vote_points".to_string(), 3)]
    );
    assert_eq!(
        vote::record(&pg, &cb("NOSUCHTOKEN1", Ok(()), 0))
            .await
            .unwrap(),
        Outcome::UnknownVoter
    );
    assert_eq!(
        vote::record(&pg, &cb(lower, Err("Already voted"), 0))
            .await
            .unwrap(),
        Outcome::Failed
    );
    // Cooldown over: credited again; another site has its own cooldown.
    assert_eq!(
        vote::record(&pg, &cb(lower, Ok(()), 0)).await.unwrap(),
        Outcome::Credited
    );
    assert_eq!(vote::last_credited(&pg, a).await.unwrap().len(), 1);
    let log = vote::recent(&pg, 50).await.unwrap();
    assert_eq!(log.len(), 23);
    assert_eq!(log[1].detail.as_deref(), Some("Already voted"));
    sqlx::query("UPDATE vote_event SET created_at = now() - interval '91 days'")
        .execute(&pg)
        .await
        .unwrap();
    assert_eq!(vote::prune_ips(&pg, 90).await.unwrap(), 3);
    drop_db(pg, admin, name).await;
}

#[tokio::test]
async fn a_season_reward_is_paid_once_under_parallel_passes() {
    let Some((pg, admin, name)) = db().await else {
        return;
    };
    let account = escrow::create_account(&pg, "s@example.org", "S")
        .await
        .unwrap();
    let now = time::OffsetDateTime::now_utc();
    let rewards = [midgard_store::season::RewardRange {
        from: 1,
        to: 1,
        reward: Reward::Points {
            currency: "event_points".into(),
            amount: 7,
        },
    }];
    let s = midgard_store::season::create(
        &pg,
        &midgard_store::season::NewSeason {
            realm_id: "hr",
            name: "S",
            metric: "base",
            starts_at: now - time::Duration::hours(1),
            ends_at: now + time::Duration::hours(1),
            rewards: &rewards,
        },
        account,
    )
    .await
    .unwrap();
    assert!(midgard_store::season::start(&pg, s.id, &[]).await.unwrap());
    let row = midgard_store::season::ResultRow {
        char_id: 150001,
        rank: 1,
        name: "Alpha".into(),
        class: 0,
        base_level: 99,
        job_level: 50,
        guild: None,
        value: 99,
        game_account_id: 2000001,
        reward: Some(sqlx::types::Json(rewards[0].reward.clone())),
        account_id: None,
        paid_at: None,
    };
    // Two servers finishing at once: one wins.
    let (a, b) = tokio::join!(
        midgard_store::season::finish(&pg, s.id, std::slice::from_ref(&row)),
        midgard_store::season::finish(&pg, s.id, std::slice::from_ref(&row))
    );
    assert_eq!(a.unwrap() as u8 + b.unwrap() as u8, 1);
    let mut tasks = Vec::new();
    for _ in 0..20 {
        let pg = pg.clone();
        tasks.push(tokio::spawn(async move {
            midgard_store::season::pay(&pg, s.id, 150001, account)
                .await
                .unwrap()
        }));
    }
    let mut paid = 0;
    for t in tasks {
        paid += u32::from(t.await.unwrap());
    }
    assert_eq!(paid, 1);
    let (n, sum): (i64, Option<i64>) = sqlx::query_as(
        "SELECT COUNT(*), SUM(amount)::bigint FROM ledger_entry WHERE account_id = $1",
    )
    .bind(account)
    .fetch_one(&pg)
    .await
    .unwrap();
    assert_eq!((n, sum), (1, Some(7)));
    drop_db(pg, admin, name).await;
}

fn product(price: i64, per_account: Option<i32>) -> midgard_store::shop::ProductInput {
    use midgard_store::shop::{ProductInput, Stack};
    ProductInput {
        name: "Bundle".into(),
        description: String::new(),
        category: String::new(),
        items: vec![
            Stack {
                nameid: 501,
                amount: 10,
            },
            Stack {
                nameid: 2220,
                amount: 1,
            },
        ],
        currency: "credits".into(),
        price,
        per_account,
        available_from: None,
        available_until: None,
        active: true,
        sort: 0,
    }
}

async fn buy_parallel(
    pg: &PgPool,
    account: Uuid,
    product: Uuid,
    keys: Vec<Uuid>,
) -> Vec<midgard_store::shop::Bought> {
    let tasks: Vec<_> = keys
        .into_iter()
        .map(|key| {
            let pg = pg.clone();
            tokio::spawn(async move {
                midgard_store::shop::buy(&pg, account, product, key, |_| true)
                    .await
                    .unwrap()
            })
        })
        .collect();
    let mut out = Vec::new();
    for t in tasks {
        out.push(t.await.unwrap());
    }
    out
}

#[tokio::test]
async fn shop_purchases_never_overspend_pass_the_limit_or_refund_what_left_the_inbox() {
    use midgard_store::shop::{self, Bought, Refunded};
    let Some((pg, admin, name)) = db().await else {
        return;
    };
    let a = escrow::create_account(&pg, "a@example.org", "A")
        .await
        .unwrap();
    let staff = escrow::create_account(&pg, "s@example.org", "S")
        .await
        .unwrap();
    let credit = |amount| Posting {
        currency: "credits",
        ..posting(a, amount, None)
    };
    ledger::post(&pg, &credit(1000)).await.unwrap();
    let p1 = shop::create_product(&pg, &product(300, None))
        .await
        .unwrap();

    // 10 clicks at once with 1000 credits for 300 each: three purchases, never below zero.
    let r = buy_parallel(&pg, a, p1, (0..10).map(|_| Uuid::now_v7()).collect()).await;
    let done: Vec<Uuid> = r
        .iter()
        .filter_map(|b| match b {
            Bought::Done { order_id, .. } => Some(*order_id),
            _ => None,
        })
        .collect();
    assert_eq!(done.len(), 3, "{r:?}");
    assert!(
        r.iter()
            .all(|b| matches!(b, Bought::Done { .. } | Bought::Insufficient { .. }))
    );
    assert_eq!(
        ledger::balances(&pg, a).await.unwrap(),
        vec![("credits".to_string(), 100)]
    );
    let stacks: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM escrow_item WHERE account_id = $1 AND source = 'shop' AND state = 'pending'",
    )
    .bind(a)
    .fetch_one(&pg)
    .await
    .unwrap();
    assert_eq!(stacks, 6, "two stacks per order in the inbox");

    // The same click sent ten times: one purchase.
    ledger::post(&pg, &credit(900)).await.unwrap();
    let key = Uuid::now_v7();
    let r = buy_parallel(&pg, a, p1, vec![key; 10]).await;
    assert_eq!(
        r.iter()
            .filter(|b| matches!(b, Bought::Done { .. }))
            .count(),
        1,
        "{r:?}"
    );
    assert_eq!(
        r.iter()
            .filter(|b| matches!(b, Bought::Again { .. }))
            .count(),
        9
    );
    assert_eq!(
        ledger::balances(&pg, a).await.unwrap(),
        vec![("credits".to_string(), 700)]
    );

    // At most two per account, also when clicked in parallel; a refunded one does not count.
    let p2 = shop::create_product(&pg, &product(1, Some(2)))
        .await
        .unwrap();
    let r = buy_parallel(&pg, a, p2, (0..10).map(|_| Uuid::now_v7()).collect()).await;
    let limited: Vec<Uuid> = r
        .iter()
        .filter_map(|b| match b {
            Bought::Done { order_id, .. } => Some(*order_id),
            _ => None,
        })
        .collect();
    assert_eq!(limited.len(), 2, "{r:?}");
    assert_eq!(r.iter().filter(|b| matches!(b, Bought::Limit)).count(), 8);

    // Not on sale: switched off, not yet, policy says no.
    let mut off = product(1, None);
    off.active = false;
    let p3 = shop::create_product(&pg, &off).await.unwrap();
    let mut later = product(1, None);
    later.available_from = Some(time::OffsetDateTime::now_utc() + time::Duration::hours(1));
    let p4 = shop::create_product(&pg, &later).await.unwrap();
    for p in [p3, p4, Uuid::now_v7()] {
        assert_eq!(
            shop::buy(&pg, a, p, Uuid::now_v7(), |_| true)
                .await
                .unwrap(),
            Bought::NotOnSale
        );
    }
    assert_eq!(
        shop::buy(&pg, a, p1, Uuid::now_v7(), |_| false)
            .await
            .unwrap(),
        Bought::NotOnSale
    );

    // Refund: back while waiting, once; the limit frees up.
    let before = ledger::balances(&pg, a).await.unwrap()[0].1;
    assert!(matches!(
        shop::refund(&pg, limited[0], staff, "test").await.unwrap(),
        Refunded::Done { .. }
    ));
    assert_eq!(
        shop::refund(&pg, limited[0], staff, "test").await.unwrap(),
        Refunded::AlreadyRefunded
    );
    assert_eq!(ledger::balances(&pg, a).await.unwrap()[0].1, before + 1);
    assert!(matches!(
        shop::buy(&pg, a, p2, Uuid::now_v7(), |_| true)
            .await
            .unwrap(),
        Bought::Done { .. }
    ));

    // One stack already received in game: no refund, nothing changed.
    let order = done[0];
    sqlx::query(
        "UPDATE escrow_item SET state = 'received' WHERE id = \
         (SELECT id FROM escrow_item WHERE source_ref = $1 ORDER BY id LIMIT 1)",
    )
    .bind(order.to_string())
    .execute(&pg)
    .await
    .unwrap();
    let before = ledger::balances(&pg, a).await.unwrap();
    assert_eq!(
        shop::refund(&pg, order, staff, "test").await.unwrap(),
        Refunded::Delivered
    );
    assert_eq!(ledger::balances(&pg, a).await.unwrap(), before);
    let states: Vec<String> =
        sqlx::query_scalar("SELECT state FROM escrow_item WHERE source_ref = $1 ORDER BY id")
            .bind(order.to_string())
            .fetch_all(&pg)
            .await
            .unwrap();
    assert_eq!(states, ["received", "pending"]);
    assert_eq!(
        shop::orders_of(&pg, a, 100).await.unwrap().len(),
        3 + 1 + 2 + 1
    );
    assert!(ledger::mismatches(&pg).await.unwrap().is_empty());
    drop_db(pg, admin, name).await;
}

#[tokio::test]
async fn a_donation_is_credited_once_and_refunds_take_back_what_the_balance_allows() {
    use midgard_store::donation::{self, Adjusted, Credited, NewPayment};
    let Some((pg, admin, name)) = db().await else {
        return;
    };
    let a = escrow::create_account(&pg, "d@example.org", "D")
        .await
        .unwrap();
    let new = |package: &'static str| NewPayment {
        account_id: a,
        provider: "stripe",
        package,
        amount: 1000,
        currency: "eur",
        credits: 500,
    };
    let p = donation::create(&pg, &new("p10")).await.unwrap();
    donation::set_external_id(&pg, p, "cs_1").await.unwrap();

    // Webhook retries, the return page and the reconciler at once: credited once.
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let pg = pg.clone();
            tokio::spawn(async move { donation::credit(&pg, p, Some("pi_1")).await.unwrap() })
        })
        .collect();
    let mut done = 0;
    for t in tasks {
        match t.await.unwrap() {
            Credited::Done { credits, .. } => {
                assert_eq!(credits, 500);
                done += 1;
            }
            Credited::Already => {}
            Credited::NotFound => panic!("payment vanished"),
        }
    }
    assert_eq!(done, 1);
    let credits = |pg: PgPool| async move {
        ledger::balances(&pg, a)
            .await
            .unwrap()
            .into_iter()
            .find(|(c, _)| c == "credits")
            .map_or(0, |(_, b)| b)
    };
    assert_eq!(credits(pg.clone()).await, 500);
    assert!(
        !donation::close(&pg, p, "expired").await.unwrap(),
        "a paid payment stays paid"
    );

    // Half refunded, the same event again, then a late older event: 250 back once.
    for refunded in [500, 500, 300] {
        donation::adjust(&pg, "stripe", "pi_1", Some(refunded), None)
            .await
            .unwrap();
    }
    assert_eq!(credits(pg.clone()).await, 250);

    // The player spent most of it; the rest of the refund takes what is there and records the shortfall.
    ledger::post(
        &pg,
        &Posting {
            currency: "credits",
            ..posting(a, -200, None)
        },
    )
    .await
    .unwrap();
    let r = donation::adjust(&pg, "stripe", "pi_1", Some(1000), None)
        .await
        .unwrap();
    assert!(
        matches!(
            r,
            Adjusted::Done {
                booked: 50,
                shortfall: 200,
                ..
            }
        ),
        "{r:?}"
    );
    assert_eq!(credits(pg.clone()).await, 0);

    // A chargeback on a second payment withholds everything until it is won.
    let q = donation::create(&pg, &new("p10")).await.unwrap();
    donation::credit(&pg, q, Some("pi_2")).await.unwrap();
    assert_eq!(credits(pg.clone()).await, 500);
    donation::adjust(&pg, "stripe", "pi_2", None, Some("needs_response"))
        .await
        .unwrap();
    assert_eq!(credits(pg.clone()).await, 0);
    donation::adjust(&pg, "stripe", "pi_2", None, Some("won"))
        .await
        .unwrap();
    assert_eq!(credits(pg.clone()).await, 500);

    // Unknown or unpaid payments book nothing.
    assert_eq!(
        donation::adjust(&pg, "stripe", "pi_x", Some(1), None)
            .await
            .unwrap(),
        Adjusted::NotFound
    );
    let open = donation::create(&pg, &new("p10")).await.unwrap();
    sqlx::query("UPDATE payment SET external_ref = 'pi_3' WHERE id = $1")
        .bind(open)
        .execute(&pg)
        .await
        .unwrap();
    assert_eq!(
        donation::adjust(&pg, "stripe", "pi_3", Some(1000), None)
            .await
            .unwrap(),
        Adjusted::NotPaid
    );
    assert_eq!(credits(pg.clone()).await, 500);
    assert!(ledger::mismatches(&pg).await.unwrap().is_empty());
    drop_db(pg, admin, name).await;
}

#[tokio::test]
async fn game_account_data_waits_for_an_unreachable_realm_and_is_given_up_after_days() {
    use midgard_store::accounts::{self, CreateMaster};
    let Some((pg, admin, name)) = db().await else {
        return;
    };
    let id = |email: &str, nick: &str, verified: bool| {
        let pg = pg.clone();
        let (email, nick) = (email.to_owned(), nick.to_owned());
        async move {
            match accounts::create_master(
                &pg,
                &email,
                &nick,
                "hash",
                "en",
                Some(b"sealed"),
                verified,
            )
            .await
            .unwrap()
            {
                CreateMaster::Created(id) => id,
                _ => panic!("not created"),
            }
        }
    };
    let fresh = id("a@cp.test", "Fresh_one", true).await;
    let stale = id("b@cp.test", "Stale_one", true).await;
    let unconfirmed = id("c@cp.test", "Unconfirmed", false).await;

    // Taken once; put back after a failed pass, and only if nothing else is stored.
    assert_eq!(
        accounts::take_signup_secret(&pg, fresh).await.unwrap(),
        Some(b"sealed".to_vec())
    );
    assert_eq!(
        accounts::take_signup_secret(&pg, fresh).await.unwrap(),
        None
    );
    accounts::keep_signup_secret(&pg, fresh, b"sealed")
        .await
        .unwrap();
    accounts::keep_signup_secret(&pg, fresh, b"other")
        .await
        .unwrap();
    assert_eq!(
        accounts::take_signup_secret(&pg, fresh).await.unwrap(),
        Some(b"sealed".to_vec())
    );
    accounts::keep_signup_secret(&pg, fresh, b"sealed")
        .await
        .unwrap();

    let (ids, gave_up) = accounts::waiting_for_game_accounts(&pg, 3).await.unwrap();
    assert_eq!(gave_up, 0);
    assert!(
        ids.contains(&fresh) && ids.contains(&stale),
        "confirmed ones wait"
    );
    assert!(
        !ids.contains(&unconfirmed),
        "an unconfirmed address is not a reason to make accounts"
    );

    sqlx::query("UPDATE account SET created_at = now() - interval '5 days' WHERE id = $1")
        .bind(stale)
        .execute(&pg)
        .await
        .unwrap();
    let (ids, gave_up) = accounts::waiting_for_game_accounts(&pg, 3).await.unwrap();
    assert_eq!(
        (ids, gave_up),
        (vec![fresh], 1),
        "the old one is dropped with its sealed password"
    );
    assert_eq!(
        accounts::take_signup_secret(&pg, stale).await.unwrap(),
        None
    );
    drop_db(pg, admin, name).await;
}
