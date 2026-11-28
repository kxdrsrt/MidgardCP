-- Second-factor attempts (TOTP and recovery codes) per account, kept 24 h: a daily cap that survives restarts and holds
-- across instances. A row is written before the code is checked and removed when it was right, so parallel guesses
-- all count.
CREATE TABLE mfa_attempt (
    id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account_id uuid NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    at         timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX mfa_attempt_account ON mfa_attempt (account_id, at);
