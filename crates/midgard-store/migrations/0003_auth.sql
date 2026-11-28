-- Accounts, sessions, 2FA, e-mail tokens, game account links (docs/03 §1–2, docs/04 §2).

-- Server-side sessions: only a hash of the cookie token is stored. auth_epoch must match the account's
-- (password reset, 2FA reset or lock raise it and so end every other session at once).
CREATE TABLE session (
    id           uuid PRIMARY KEY,
    token_hash   bytea NOT NULL UNIQUE,
    account_id   uuid NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    auth_epoch   integer NOT NULL,
    csrf_token   text NOT NULL,
    mfa_passed   boolean NOT NULL DEFAULT false,
    reauth_at    timestamptz,
    created_at   timestamptz NOT NULL DEFAULT now(),
    last_seen_at timestamptz NOT NULL DEFAULT now(),
    expires_at   timestamptz NOT NULL,
    ip           inet,
    user_agent   text
);
CREATE INDEX session_account ON session (account_id);

CREATE TABLE account_totp (
    account_id     uuid PRIMARY KEY REFERENCES account (id) ON DELETE CASCADE,
    secret_enc     bytea NOT NULL,
    confirmed_at   timestamptz,
    last_step      bigint NOT NULL DEFAULT 0,
    recovery_hashes text[] NOT NULL DEFAULT '{}'
);

CREATE TABLE email_token (
    token_hash  bytea PRIMARY KEY,
    account_id  uuid NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    purpose     text NOT NULL CHECK (purpose IN ('verify', 'reset')),
    expires_at  timestamptz NOT NULL,
    used_at     timestamptz
);

-- One game account belongs to at most one web account.
CREATE TABLE game_account_link (
    account_id      uuid NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    realm_id        text NOT NULL,
    game_account_id integer NOT NULL,
    userid          text NOT NULL,
    created_by_cp   boolean NOT NULL DEFAULT false,
    linked_at       timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (realm_id, game_account_id)
);
CREATE INDEX game_account_link_account ON game_account_link (account_id, realm_id);

ALTER TABLE account ADD COLUMN locked_until timestamptz;
