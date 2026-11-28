-- The realm a player's pages show first (the realm switcher still overrides it in the browser). NULL: the first realm.
ALTER TABLE account ADD COLUMN preferred_realm text CHECK (preferred_realm IS NULL OR char_length(preferred_realm) BETWEEN 1 AND 32);
