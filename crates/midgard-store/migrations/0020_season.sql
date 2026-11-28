-- Seasons (module `seasons`, docs/05-features.md): a ranking over a time window, frozen at the end and paid into the
-- web inbox or the ledger. Results keep the names and values of that moment.
CREATE TABLE season (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    realm_id    text NOT NULL,
    name        text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 60),
    metric      text NOT NULL CHECK (metric IN ('base', 'mvp', 'pvp')),
    starts_at   timestamptz NOT NULL,
    ends_at     timestamptz NOT NULL CHECK (ends_at > starts_at),
    -- [{"from": 1, "to": 3, "reward": {"kind": "item", "nameid": 607, "amount": 5}}, …]
    rewards     jsonb NOT NULL DEFAULT '[]',
    state       text NOT NULL DEFAULT 'scheduled' CHECK (state IN ('scheduled', 'running', 'finished', 'cancelled')),
    created_by  uuid REFERENCES account (id) ON DELETE SET NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    started_at  timestamptz,
    finished_at timestamptz
);
CREATE INDEX season_open ON season (state) WHERE state IN ('scheduled', 'running');

-- Values at the start, for metrics that count up forever (PvP kills): the season counts what was added.
CREATE TABLE season_baseline (
    season_id bigint NOT NULL REFERENCES season (id) ON DELETE CASCADE,
    char_id   integer NOT NULL,
    value     bigint NOT NULL,
    PRIMARY KEY (season_id, char_id)
);

CREATE TABLE season_result (
    season_id       bigint NOT NULL REFERENCES season (id) ON DELETE CASCADE,
    char_id         integer NOT NULL,
    rank            integer NOT NULL,
    name            text NOT NULL,
    class           integer NOT NULL,
    base_level      integer NOT NULL,
    job_level       integer NOT NULL,
    guild           text,
    value           bigint NOT NULL,
    game_account_id integer NOT NULL,
    -- The reward of this rank (null: none). Paid once: `paid_at` is set in the same transaction as the payment.
    reward          jsonb,
    account_id      uuid REFERENCES account (id) ON DELETE SET NULL,
    paid_at         timestamptz,
    escrow_id       uuid,
    ledger_id       bigint,
    PRIMARY KEY (season_id, char_id)
);
CREATE INDEX season_result_unpaid ON season_result (season_id) WHERE reward IS NOT NULL AND paid_at IS NULL;
