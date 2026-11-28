-- Public character profiles (opt-in). A profile is shown only while the character's game account is still linked to
-- the web account that made it public (checked on every request), so it ends with an unlink or account transfer.
CREATE TABLE char_profile (
    realm_id        text NOT NULL,
    char_id         integer NOT NULL,
    account_id      uuid NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    public          boolean NOT NULL DEFAULT false,
    show_equipment  boolean NOT NULL DEFAULT false,
    updated_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (realm_id, char_id)
);
CREATE INDEX char_profile_public ON char_profile (realm_id) WHERE public;
