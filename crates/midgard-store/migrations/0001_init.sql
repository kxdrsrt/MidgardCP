-- MidgardCP schema, part 1: setup, accounts (minimal until M2), realm probe results, audit log.
CREATE EXTENSION IF NOT EXISTS citext;

CREATE TABLE account (
    id              uuid PRIMARY KEY,
    email           citext NOT NULL UNIQUE,
    email_verified_at timestamptz,
    password_hash   text,
    display_name    text NOT NULL,
    locale          text NOT NULL DEFAULT 'en',
    is_admin        boolean NOT NULL DEFAULT false,
    status          text NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'locked', 'deleted')),
    auth_epoch      integer NOT NULL DEFAULT 0,
    created_at      timestamptz NOT NULL DEFAULT now()
);

-- First-boot token: only its hash is stored; the plain token is printed once to the log.
CREATE TABLE setup_state (
    id          smallint PRIMARY KEY DEFAULT 1 CHECK (id = 1),
    token_hash  bytea NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz NOT NULL,
    consumed_at timestamptz
);

CREATE TABLE realm_capability (
    realm_id   text PRIMARY KEY,
    report     jsonb NOT NULL,
    probed_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE audit_log (
    id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    at         timestamptz NOT NULL DEFAULT now(),
    actor_id   uuid,
    action     text NOT NULL,
    target     text,
    realm_id   text,
    ip         inet,
    details    jsonb NOT NULL DEFAULT '{}'
);
CREATE INDEX audit_log_at ON audit_log (at DESC);

-- The audit log is append-only.
CREATE FUNCTION audit_log_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'audit_log is append-only';
END $$;
CREATE TRIGGER audit_log_no_change BEFORE UPDATE OR DELETE ON audit_log
    FOR EACH ROW EXECUTE FUNCTION audit_log_immutable();
