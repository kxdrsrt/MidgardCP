-- Other accounts that sign in to a web account (docs/04-security.md §2): Discord, Google, Apple, Steam. One identity
-- per provider per web account; an identity belongs to at most one web account.
CREATE TABLE account_identity (
    provider     text NOT NULL CHECK (provider IN ('discord', 'google', 'apple', 'steam')),
    subject      text NOT NULL CHECK (char_length(subject) BETWEEN 1 AND 255),
    account_id   uuid NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    -- What the provider said at the last sign-in (shown to the owner, not used to match accounts).
    email        text,
    display_name text,
    created_at   timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (provider, subject),
    UNIQUE (account_id, provider)
);
