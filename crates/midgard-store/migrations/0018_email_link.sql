-- Sign-in and sign-up by e-mail link (docs/04-security.md §2). Every mail carries a link and the 6-digit code; using
-- one uses both. Only keyed hashes are stored.
ALTER TABLE login_code ADD COLUMN link_hash bytea;
CREATE UNIQUE INDEX login_code_link ON login_code (link_hash) WHERE link_hash IS NOT NULL;

-- A sign-up without a password: the account is made only when the link or the code is used (that also confirms the
-- address). After a provider without an e-mail address (Steam), the identity waits here too, so nobody can tie their
-- provider account to an address they do not own.
CREATE TABLE signup_link (
    id           uuid PRIMARY KEY,
    email        citext NOT NULL,
    display_name text NOT NULL,
    locale       text NOT NULL,
    provider     text,
    subject      text,
    link_hash    bytea NOT NULL UNIQUE,
    code_hash    bytea NOT NULL,
    attempts     integer NOT NULL DEFAULT 0,
    created_at   timestamptz NOT NULL DEFAULT now(),
    expires_at   timestamptz NOT NULL,
    used_at      timestamptz,
    CHECK ((provider IS NULL) = (subject IS NULL))
);
CREATE INDEX signup_link_email ON signup_link (email, created_at DESC);
