-- War of Emperium history. rAthena keeps only the current owner (`guild_castle`); MidgardCP compares it on every
-- status check and adds a row when the owner of a castle changes. `first_seen`: the owner found the first time a
-- castle was observed, so "held since" is only a lower bound. Changes and recaptures within one check interval
-- (30 s by default) are not seen.
CREATE TABLE castle_owner (
    id         bigserial PRIMARY KEY,
    realm_id   text NOT NULL,
    castle_id  integer NOT NULL,
    -- 0 = nobody
    guild_id   integer NOT NULL,
    -- The name at the time (guilds can be renamed or disbanded later).
    guild_name text,
    at         timestamptz NOT NULL DEFAULT now(),
    first_seen boolean NOT NULL DEFAULT false
);
CREATE INDEX castle_owner_castle ON castle_owner (realm_id, castle_id, at DESC, id DESC);
CREATE INDEX castle_owner_recent ON castle_owner (realm_id, at DESC, id DESC);
