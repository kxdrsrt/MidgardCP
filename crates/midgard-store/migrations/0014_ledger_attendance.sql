-- Web currencies (docs/03-data-model.md §3): the ledger is the source of truth; `wallet` caches the balance and is
-- written in the same transaction under a row lock. A posting with a known `idem_key` is not booked twice.
CREATE TABLE wallet (
    account_id uuid NOT NULL REFERENCES account (id),
    currency   text NOT NULL,
    balance    bigint NOT NULL DEFAULT 0 CHECK (balance >= 0),
    PRIMARY KEY (account_id, currency)
);

CREATE TABLE ledger_entry (
    id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account_id    uuid NOT NULL REFERENCES account (id),
    currency      text NOT NULL CHECK (currency ~ '^[a-z][a-z0-9_]{1,31}$'),
    amount        bigint NOT NULL CHECK (amount <> 0),
    balance_after bigint NOT NULL CHECK (balance_after >= 0),
    -- attendance, vote, staff, shop, refund …
    reason        text NOT NULL,
    ref_type      text,
    ref_id        text,
    idem_key      text UNIQUE,
    created_by    uuid REFERENCES account (id) ON DELETE SET NULL,
    created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ledger_entry_account ON ledger_entry (account_id, id DESC);

CREATE FUNCTION ledger_entry_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'ledger_entry is append-only';
END $$;
CREATE TRIGGER ledger_entry_no_change BEFORE UPDATE OR DELETE ON ledger_entry
    FOR EACH ROW EXECUTE FUNCTION ledger_entry_immutable();

-- Daily attendance: one claim per account and local day. `streak` counts consecutive days; `step` is the calendar
-- position that was paid out (0-based).
CREATE TABLE attendance_claim (
    account_id uuid NOT NULL REFERENCES account (id),
    day        date NOT NULL,
    streak     integer NOT NULL CHECK (streak >= 1),
    step       integer NOT NULL CHECK (step >= 0),
    reward     jsonb NOT NULL,
    escrow_id  uuid REFERENCES escrow_item (id),
    ledger_id  bigint REFERENCES ledger_entry (id),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account_id, day)
);
