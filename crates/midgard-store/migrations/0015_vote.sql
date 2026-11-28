-- Vote for points (docs/03-data-model.md §4). The vote link carries an opaque token instead of a name or e-mail;
-- every callback is logged (also refused ones) so staff can see why a vote did not count. IPs are pruned after 90 days.
CREATE TABLE vote_token (
    account_id uuid PRIMARY KEY REFERENCES account (id),
    token      text NOT NULL UNIQUE CHECK (token ~ '^[A-Z0-9]{12}$')
);

CREATE TABLE vote_event (
    id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    site_id    text NOT NULL,
    account_id uuid REFERENCES account (id),
    voter      text,
    voter_ip   text,
    source_ip  text,
    -- credited: paid; cooldown: voted again too soon; unknown_voter: no account with that token; failed: the site
    -- says the vote did not count; no_reward: counted, but the reward could not be paid
    result     text NOT NULL CHECK (result IN ('credited', 'cooldown', 'unknown_voter', 'failed', 'no_reward')),
    detail     text,
    escrow_id  uuid REFERENCES escrow_item (id),
    ledger_id  bigint REFERENCES ledger_entry (id),
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX vote_event_credited ON vote_event (account_id, site_id, created_at DESC) WHERE result = 'credited';
CREATE INDEX vote_event_at ON vote_event (created_at DESC);
