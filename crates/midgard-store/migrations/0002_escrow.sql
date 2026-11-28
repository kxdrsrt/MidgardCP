-- Web inbox (escrow) and delivery attempts (docs/02 §5.3, docs/03 §3).
-- v1: one escrow item = one item stack; bundles are split when they are created.
CREATE TABLE escrow_item (
    id            uuid PRIMARY KEY,
    account_id    uuid NOT NULL REFERENCES account (id),
    source        text NOT NULL,
    source_ref    text,
    item          jsonb NOT NULL,
    state         text NOT NULL DEFAULT 'pending'
                  CHECK (state IN ('pending', 'delivering', 'in_game', 'received', 'needs_review', 'revoked', 'expired')),
    delivery_id   uuid UNIQUE,
    realm_id      text,
    target        text CHECK (target IN ('rodex', 'claim')),
    game_account_id integer,
    char_id       integer,
    lease_until   timestamptz,
    lease_token   uuid,
    note          text,
    checked_at    timestamptz,
    expires_at    timestamptz,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    -- While a delivery is under way, its target is fixed.
    CHECK (state <> 'delivering' OR (delivery_id IS NOT NULL AND realm_id IS NOT NULL AND target IS NOT NULL
                                     AND lease_until IS NOT NULL AND lease_token IS NOT NULL))
);
CREATE INDEX escrow_item_account ON escrow_item (account_id, state);
CREATE INDEX escrow_item_lease ON escrow_item (lease_until) WHERE state = 'delivering';
CREATE INDEX escrow_item_in_game ON escrow_item (checked_at NULLS FIRST) WHERE state = 'in_game';

CREATE TABLE delivery_attempt (
    id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    escrow_item_id uuid NOT NULL REFERENCES escrow_item (id),
    delivery_id    uuid NOT NULL,
    realm_id       text NOT NULL,
    result         text NOT NULL,
    detail         text,
    at             timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX delivery_attempt_item ON delivery_attempt (escrow_item_id);
