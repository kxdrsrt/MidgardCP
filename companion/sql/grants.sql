-- MidgardCP database users for one rAthena realm (docs/02-rathena-integration.md §1).
-- Replace the database name `ragnarok`, the host part and the passwords. Run as an administrator.
-- Read user: everything MidgardCP shows. Write user: only the enumerated write operations.

CREATE USER IF NOT EXISTS 'midgard_ro'@'%' IDENTIFIED BY 'change-me-ro';
GRANT SELECT ON `ragnarok`.* TO 'midgard_ro'@'%';

CREATE USER IF NOT EXISTS 'midgard_rw'@'%' IDENTIFIED BY 'change-me-rw';
GRANT SELECT ON `ragnarok`.* TO 'midgard_rw'@'%';
GRANT INSERT, UPDATE (`user_pass`, `email`, `state`, `unban_time`, `group_id`) ON `ragnarok`.`login` TO 'midgard_rw'@'%';
GRANT UPDATE (`last_map`, `last_x`, `last_y`, `char_num`, `hair`, `hair_color`, `clothes_color`, `body`)
    ON `ragnarok`.`char` TO 'midgard_rw'@'%';
GRANT INSERT, DELETE ON `ragnarok`.`ipbanlist` TO 'midgard_rw'@'%';
GRANT SELECT, INSERT, UPDATE ON `ragnarok`.`midgardcp_receipt` TO 'midgard_rw'@'%';
GRANT SELECT, INSERT, UPDATE ON `ragnarok`.`midgardcp_claim` TO 'midgard_rw'@'%';

-- Only for delivery = "rodex":
-- GRANT INSERT, DELETE ON `ragnarok`.`mail` TO 'midgard_rw'@'%';
-- GRANT INSERT ON `ragnarok`.`mail_attachments` TO 'midgard_rw'@'%';

-- Only with OdinGuard (docs/07-ecosystem.md §2, Staff → Anti-Cheat; kick also after web bans):
-- GRANT INSERT, DELETE ON `ragnarok`.`og_ban` TO 'midgard_rw'@'%';
-- GRANT UPDATE (`state`) ON `ragnarok`.`og_flag` TO 'midgard_rw'@'%';
-- GRANT INSERT ON `ragnarok`.`og_command` TO 'midgard_rw'@'%';
