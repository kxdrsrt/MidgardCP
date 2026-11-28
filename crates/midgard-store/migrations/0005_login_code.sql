-- Sign-in with a code from an e-mail (replaces the password, never the second factor).
CREATE TABLE login_code (
    id          uuid PRIMARY KEY,
    account_id  uuid NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    -- Keyed hash of the 6 digits (server secret + account), see midgard-server api/auth.rs.
    code_hash   bytea NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz NOT NULL,
    attempts    integer NOT NULL DEFAULT 0,
    used_at     timestamptz
);
CREATE INDEX login_code_account ON login_code (account_id, created_at DESC);
