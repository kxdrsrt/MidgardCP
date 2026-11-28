-- API keys for tools (docs/04-security.md §6): `mcp_<prefix>_<secret>`, shown once; only the prefix (to find the key)
-- and a BLAKE2b-256 of the whole key are stored. Scopes say what a key may do, the tier how often.
CREATE TABLE api_key (
    id           uuid PRIMARY KEY,
    prefix       text NOT NULL UNIQUE CHECK (prefix ~ '^[A-Za-z0-9]{8}$'),
    hash         bytea NOT NULL CHECK (length(hash) = 32),
    name         text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    scopes       text[] NOT NULL CHECK (cardinality(scopes) > 0),
    tier         text NOT NULL CHECK (tier IN ('standard', 'high')),
    created_by   uuid REFERENCES account (id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    expires_at   timestamptz,
    last_used_at timestamptz,
    revoked_at   timestamptz
);
