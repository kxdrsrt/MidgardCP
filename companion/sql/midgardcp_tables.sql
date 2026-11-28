-- MidgardCP companion tables for an rAthena database (docs/02-rathena-integration.md §5).
-- Run once in each realm database. They do not change any rAthena table. Both must be InnoDB:
-- MidgardCP writes them in the same transaction as the delivery itself.

-- One row per delivery; written first, so a repeated delivery id can never write twice.
-- state 'void' is a tombstone: a delivery that was given up can never be written later.
CREATE TABLE IF NOT EXISTS `midgardcp_receipt` (
  `delivery_id`    BINARY(16)      NOT NULL,
  `escrow_item_id` BINARY(16)      NULL,
  `account_id`     INT UNSIGNED    NOT NULL DEFAULT 0,
  `char_id`        INT UNSIGNED    NOT NULL DEFAULT 0,
  `mail_id`        BIGINT UNSIGNED NULL,
  `created_at`     DATETIME        NOT NULL DEFAULT CURRENT_TIMESTAMP,
  `state`          ENUM('sent','received','recalled','void') NOT NULL DEFAULT 'sent',
  PRIMARY KEY (`delivery_id`),
  KEY `account_id` (`account_id`)
) ENGINE=InnoDB;

-- Delivery path "claim": the courier NPC (companion/npc/midgardcp_courier.txt) hands these out in game.
CREATE TABLE IF NOT EXISTS `midgardcp_claim` (
  `id`              BIGINT UNSIGNED  NOT NULL AUTO_INCREMENT,
  `delivery_id`     BINARY(16)       NOT NULL,
  `account_id`      INT UNSIGNED     NOT NULL,
  `kind`            ENUM('item','cash') NOT NULL DEFAULT 'item',
  `nameid`          INT UNSIGNED     NOT NULL DEFAULT 0,
  `amount`          INT UNSIGNED     NOT NULL DEFAULT 1,
  `refine`          TINYINT UNSIGNED NOT NULL DEFAULT 0,
  `identify`        TINYINT UNSIGNED NOT NULL DEFAULT 1,
  `card0`           INT UNSIGNED     NOT NULL DEFAULT 0,
  `card1`           INT UNSIGNED     NOT NULL DEFAULT 0,
  `card2`           INT UNSIGNED     NOT NULL DEFAULT 0,
  `card3`           INT UNSIGNED     NOT NULL DEFAULT 0,
  `bound`           TINYINT UNSIGNED NOT NULL DEFAULT 0,
  `title`           VARCHAR(60)      NOT NULL DEFAULT '',
  `state`           ENUM('open','claimed','void') NOT NULL DEFAULT 'open',
  `claimed_char_id` INT UNSIGNED     NULL,
  `claimed_at`      DATETIME         NULL,
  `created_at`      DATETIME         NOT NULL DEFAULT CURRENT_TIMESTAMP,
  PRIMARY KEY (`id`),
  KEY `account_open` (`account_id`, `state`),
  KEY `delivery_id` (`delivery_id`)
) ENGINE=InnoDB;
