//! Characters and self-service against the dev database `ragnarok_hr`, writing as `midgard_rw` with exactly the
//! rights from companion/sql/grants.sql. Needs MIDGARD_TEST_MARIADB_ROOT and MIDGARD_TEST_MARIADB_RW.

use midgard_rathena::characters::{self as ch, FixOutcome};
use sqlx::MySqlPool;

fn var(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(v) => Some(v),
        Err(_) if std::env::var("MIDGARD_REQUIRE_DB").is_ok_and(|v| v == "1") => {
            panic!("{name} is not set but MIDGARD_REQUIRE_DB=1")
        }
        Err(_) => None,
    }
}

#[tokio::test]
async fn ownership_offline_writes_and_slot_swap() {
    let (Some(root), Some(rw)) = (
        var("MIDGARD_TEST_MARIADB_ROOT"),
        var("MIDGARD_TEST_MARIADB_RW"),
    ) else {
        return;
    };
    let root = MySqlPool::connect(&format!("{root}/ragnarok_hr"))
        .await
        .unwrap();
    let rw = MySqlPool::connect(&format!("{rw}/ragnarok_hr"))
        .await
        .unwrap();
    let tag = format!(
        "{:06x}",
        std::process::id()
            ^ std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
                & 0xffffff
    );
    let account = |name: String| {
        let root = root.clone();
        async move {
            sqlx::query("INSERT INTO `login` (`userid`, `user_pass`, `sex`, `email`) VALUES (?, 'x', 'M', 'a@b.c')")
                .bind(name)
                .execute(&root)
                .await
                .unwrap()
                .last_insert_id() as u32
        }
    };
    let mine = account(format!("m{tag}")).await;
    let other = account(format!("o{tag}")).await;
    let ch = |acc: u32, slot: u32, name: String, online: u8| {
        let root = root.clone();
        async move {
            sqlx::query(
                "INSERT INTO `char` (`account_id`, `char_num`, `name`, `class`, `last_map`, `last_x`, `last_y`, \
                 `save_map`, `save_x`, `save_y`, `hair_color`, `clothes_color`, `body`, `online`) \
                 VALUES (?, ?, ?, 7, 'broken_map', 1, 1, 'prontera', 150, 180, 9, 9, 4060, ?)",
            )
            .bind(acc)
            .bind(slot)
            .bind(name)
            .bind(online)
            .execute(&root)
            .await
            .unwrap()
            .last_insert_id() as u32
        }
    };
    let a = ch(mine, 0, format!("A{tag}"), 0).await;
    let b = ch(mine, 1, format!("B{tag}"), 0).await;
    let busy = ch(mine, 2, format!("C{tag}"), 1).await;
    let foreign = ch(other, 0, format!("F{tag}"), 0).await;
    sqlx::query("INSERT INTO `inventory` (`char_id`, `nameid`, `amount`, `equip`, `refine`, `card0`, `card1`, `option_id0`, `option_val0`) VALUES (?, 1201, 1, 2, 7, 4001, 4002, 1, 25), (?, 1202, 1, 0, 0, 0, 0, 0, 0), (?, 2301, 1, 16, 0, 255, 0, 0, 0)")
        .bind(a).bind(a).bind(a).execute(&root).await.unwrap();

    let me = [mine];
    let list = ch::list(&rw, &me).await.unwrap();
    assert_eq!(
        list.iter().map(|c| c.char_id).collect::<Vec<_>>(),
        [a, b, busy]
    );
    assert!(
        ch::detail(&rw, &me, foreign).await.unwrap().is_none(),
        "another account's char is invisible"
    );
    let d = ch::detail(&rw, &me, a).await.unwrap().unwrap();
    assert_eq!((d.stats.str, d.save_map.as_str()), (0, "prontera"));
    assert_eq!(d.equipment.len(), 2, "only equipped items");
    let weapon = d.equipment.iter().find(|e| e.nameid == 1201).unwrap();
    assert_eq!(
        (
            weapon.slots,
            weapon.refine,
            weapon.cards.as_slice(),
            weapon.options.as_slice()
        ),
        (2, 7, &[4001, 4002][..], &[(1, 25)][..])
    );
    assert!(
        d.equipment
            .iter()
            .find(|e| e.nameid == 2301)
            .unwrap()
            .cards
            .is_empty(),
        "forged: no cards"
    );

    assert_eq!(
        ch::reset_position(&rw, &me, foreign).await.unwrap(),
        FixOutcome::NotFound
    );
    assert_eq!(
        ch::reset_position(&rw, &me, busy).await.unwrap(),
        FixOutcome::Online
    );
    assert_eq!(
        ch::reset_position(&rw, &me, a).await.unwrap(),
        FixOutcome::Done
    );
    assert_eq!(
        ch::reset_position(&rw, &me, a).await.unwrap(),
        FixOutcome::Done,
        "already there"
    );
    let pos: (String, i64, i64) = sqlx::query_as("SELECT `last_map`, CAST(`last_x` AS SIGNED), CAST(`last_y` AS SIGNED) FROM `char` WHERE `char_id` = ?").bind(a).fetch_one(&root).await.unwrap();
    assert_eq!(pos, ("prontera".into(), 150, 180));
    let busy_map: String = sqlx::query_scalar("SELECT `last_map` FROM `char` WHERE `char_id` = ?")
        .bind(busy)
        .fetch_one(&root)
        .await
        .unwrap();
    assert_eq!(busy_map, "broken_map", "an online char is never written");

    sqlx::query("UPDATE `char` SET `save_map` = '', `last_map` = 'broken_map' WHERE `char_id` = ?")
        .bind(b)
        .execute(&root)
        .await
        .unwrap();
    assert_eq!(
        ch::reset_position(&rw, &me, b).await.unwrap(),
        FixOutcome::NoSavePoint
    );
    let kept: String = sqlx::query_scalar("SELECT `last_map` FROM `char` WHERE `char_id` = ?")
        .bind(b)
        .fetch_one(&root)
        .await
        .unwrap();
    assert_eq!(kept, "broken_map", "no move to an empty map");
    assert_eq!(ch::reset_look(&rw, &me, b).await.unwrap(), FixOutcome::Done);
    let look: (i64, i64, i64) = sqlx::query_as("SELECT CAST(`hair_color` AS SIGNED), CAST(`clothes_color` AS SIGNED), CAST(`body` AS SIGNED) FROM `char` WHERE `char_id` = ?").bind(b).fetch_one(&root).await.unwrap();
    assert_eq!(look, (0, 0, 0));

    assert_eq!(
        ch::swap_slots(&rw, &me, a, busy).await.unwrap(),
        FixOutcome::Online
    );
    assert_eq!(
        ch::swap_slots(&rw, &me, a, foreign).await.unwrap(),
        FixOutcome::NotFound
    );
    assert_eq!(
        ch::swap_slots(&rw, &[mine, other], a, foreign)
            .await
            .unwrap(),
        FixOutcome::NotFound,
        "only within one game account"
    );
    assert_eq!(
        ch::swap_slots(&rw, &me, a, b).await.unwrap(),
        FixOutcome::Done
    );
    let slots: Vec<(i64, i64)> = sqlx::query_as("SELECT CAST(`char_id` AS SIGNED), CAST(`char_num` AS SIGNED) FROM `char` WHERE `account_id` = ? ORDER BY `char_id`").bind(mine).fetch_all(&root).await.unwrap();
    assert_eq!(
        slots,
        [(i64::from(a), 1), (i64::from(b), 0), (i64::from(busy), 2)]
    );

    for id in [a, b, busy, foreign] {
        sqlx::query("DELETE FROM `inventory` WHERE `char_id` = ?")
            .bind(id)
            .execute(&root)
            .await
            .unwrap();
        sqlx::query("DELETE FROM `char` WHERE `char_id` = ?")
            .bind(id)
            .execute(&root)
            .await
            .unwrap();
    }
    for id in [mine, other] {
        sqlx::query("DELETE FROM `login` WHERE `account_id` = ?")
            .bind(id)
            .execute(&root)
            .await
            .unwrap();
    }
}
