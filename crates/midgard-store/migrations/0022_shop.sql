-- Shop (module `shop`, docs/03-data-model.md §5): a product is a bundle of item stacks priced in one web currency.
-- A purchase debits the ledger, writes the order and puts every stack into the web inbox in one transaction.
CREATE TABLE shop_product (
    id              uuid PRIMARY KEY,
    name            text NOT NULL CHECK (length(name) BETWEEN 1 AND 80),
    description     text NOT NULL DEFAULT '' CHECK (length(description) <= 2000),
    category        text NOT NULL DEFAULT '' CHECK (length(category) <= 40),
    -- [{"nameid": 5001, "amount": 1}, …], 1–10 stacks
    items           jsonb NOT NULL CHECK (jsonb_typeof(items) = 'array'),
    currency        text NOT NULL CHECK (currency ~ '^[a-z][a-z0-9_]{1,31}$'),
    price           bigint NOT NULL CHECK (price > 0),
    -- Purchases per account (refunded ones do not count); NULL = no limit.
    per_account     integer CHECK (per_account > 0),
    available_from  timestamptz,
    available_until timestamptz,
    active          boolean NOT NULL DEFAULT true,
    sort            integer NOT NULL DEFAULT 0,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    CHECK (available_from IS NULL OR available_until IS NULL OR available_from < available_until)
);

CREATE TABLE shop_order (
    id               uuid PRIMARY KEY,
    account_id       uuid NOT NULL REFERENCES account (id),
    product_id       uuid NOT NULL REFERENCES shop_product (id),
    -- Sent by the browser per click: the same key again returns the first order instead of buying twice.
    client_key       uuid NOT NULL,
    -- What was bought, as it was then.
    name             text NOT NULL,
    items            jsonb NOT NULL,
    currency         text NOT NULL,
    price            bigint NOT NULL,
    ledger_id        bigint NOT NULL REFERENCES ledger_entry (id),
    refunded_at      timestamptz,
    refund_ledger_id bigint REFERENCES ledger_entry (id),
    refunded_by      uuid REFERENCES account (id) ON DELETE SET NULL,
    refund_reason    text,
    created_at       timestamptz NOT NULL DEFAULT now(),
    UNIQUE (account_id, client_key),
    CHECK ((refunded_at IS NULL) = (refund_ledger_id IS NULL))
);
CREATE INDEX shop_order_account ON shop_order (account_id, created_at DESC);
CREATE INDEX shop_order_product ON shop_order (product_id, account_id);
CREATE INDEX shop_order_recent ON shop_order (created_at DESC);
