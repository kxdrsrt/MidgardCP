-- A sign-up after a provider without an e-mail address (Steam) links that provider only when the link or code is used
-- in the browser that started it: the hash of a random value in that browser's cookie (docs/04-security.md §2).
-- Otherwise anyone could type someone else's address, wait for them to finish, and sign in to their account with
-- their own Steam ID.
ALTER TABLE signup_link ADD COLUMN bind_hash bytea;
