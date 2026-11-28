-- Passkeys (docs/04-security.md, "Passkeys"): WebAuthn credentials that sign in without password and second factor.
CREATE TABLE passkey (
    id              uuid PRIMARY KEY,
    account_id      uuid NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    credential_id   bytea NOT NULL UNIQUE CHECK (length(credential_id) BETWEEN 16 AND 1023),
    -- COSE_Key as the authenticator sent it.
    public_key      bytea NOT NULL CHECK (length(public_key) <= 2048),
    alg             integer NOT NULL CHECK (alg IN (-7, -8, -257)),
    sign_count      bigint NOT NULL DEFAULT 0 CHECK (sign_count >= 0),
    name            text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 64),
    aaguid          uuid NOT NULL,
    backup_eligible boolean NOT NULL,
    backed_up       boolean NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    last_used_at    timestamptz
);
CREATE INDEX passkey_account ON passkey (account_id);

-- One-time challenges for registration, sign-in and re-authentication; taken (deleted) when used.
CREATE TABLE webauthn_challenge (
    id         uuid PRIMARY KEY,
    challenge  bytea NOT NULL CHECK (length(challenge) = 32),
    purpose    text NOT NULL CHECK (purpose IN ('register', 'login', 'reauth')),
    account_id uuid REFERENCES account (id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);
CREATE INDEX webauthn_challenge_expires ON webauthn_challenge (expires_at);
