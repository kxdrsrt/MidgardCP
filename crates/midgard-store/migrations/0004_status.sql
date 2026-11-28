-- Server status history for the status page: a sample on every state change and every 5 minutes.
CREATE TABLE realm_status_sample (
    realm_id    text NOT NULL,
    at          timestamptz NOT NULL DEFAULT now(),
    state       text NOT NULL CHECK (state IN ('online', 'degraded', 'offline', 'unknown')),
    players     integer,
    autotraders integer,
    PRIMARY KEY (realm_id, at)
);

-- All-time peak, kept when old samples are pruned.
CREATE TABLE realm_peak (
    realm_id text PRIMARY KEY,
    players  integer NOT NULL,
    at       timestamptz NOT NULL
);
