-- The Discord role MidgardCP gave a donor (module `donations`, docs/03-data-model.md §5): one row per account, so a
-- sync only calls Discord when the wanted role changed. `role_id` NULL = wanted, but the member was not in the server
-- (tried again later). No foreign key: after an account is deleted its role still has to come off.
CREATE TABLE discord_donor_role (
    account_id uuid PRIMARY KEY,
    discord_id text NOT NULL CHECK (discord_id ~ '^[0-9]{1,20}$'),
    role_id    text CHECK (role_id ~ '^[0-9]{1,20}$'),
    synced_at  timestamptz NOT NULL DEFAULT now()
);
