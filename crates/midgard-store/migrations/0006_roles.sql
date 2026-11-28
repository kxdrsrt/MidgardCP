-- Roles with permissions (docs/04-security.md §4). `rank` orders roles: staff can only act on accounts whose
-- highest rank is lower than their own. `*` = every permission.
CREATE TABLE role (
    id          text PRIMARY KEY CHECK (id ~ '^[a-z][a-z0-9_-]{0,31}$'),
    name        text NOT NULL,
    rank        integer NOT NULL CHECK (rank BETWEEN 1 AND 1000),
    builtin     boolean NOT NULL DEFAULT false
);

CREATE TABLE role_permission (
    role_id     text NOT NULL REFERENCES role (id) ON DELETE CASCADE,
    permission  text NOT NULL,
    PRIMARY KEY (role_id, permission)
);

CREATE TABLE account_role (
    account_id  uuid NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    role_id     text NOT NULL REFERENCES role (id) ON DELETE CASCADE,
    granted_by  uuid REFERENCES account (id) ON DELETE SET NULL,
    granted_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account_id, role_id)
);

INSERT INTO role (id, name, rank, builtin) VALUES
    ('admin', 'Administrator', 1000, true),
    ('gm', 'Game Master', 500, true),
    ('support', 'Support', 100, true);
INSERT INTO role_permission (role_id, permission) VALUES
    ('admin', '*'),
    ('gm', 'admin.dashboard'), ('gm', 'accounts.view'), ('gm', 'accounts.lock'), ('gm', 'game.ban'),
    ('support', 'admin.dashboard'), ('support', 'accounts.view');

-- The first administrator (and any older `is_admin` account) gets the admin role.
INSERT INTO account_role (account_id, role_id) SELECT id, 'admin' FROM account WHERE is_admin;
