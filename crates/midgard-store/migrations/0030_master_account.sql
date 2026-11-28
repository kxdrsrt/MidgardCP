-- Master account: a login name (the same name is used for the game accounts made at sign-up) and the sealed game
-- password that waits for the confirmed e-mail address.
ALTER TABLE account ADD COLUMN username citext UNIQUE;
ALTER TABLE account ADD COLUMN signup_secret bytea;

-- A sign-up by link (after a provider without a confirmed address) carries the same data.
ALTER TABLE signup_link ADD COLUMN username citext;
ALTER TABLE signup_link ADD COLUMN password_hash text;
ALTER TABLE signup_link ADD COLUMN secret bytea;
