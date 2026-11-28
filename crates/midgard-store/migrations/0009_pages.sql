-- Static pages (rules, FAQ, …) and downloads (client, patcher), managed by staff with `pages.manage`.
CREATE TABLE page (
    slug        text PRIMARY KEY CHECK (slug ~ '^[a-z0-9][a-z0-9-]{0,63}$'),
    title       text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 200),
    body_md     text NOT NULL CHECK (char_length(body_md) <= 200000),
    body_html   text NOT NULL,
    published   boolean NOT NULL DEFAULT false,
    -- Linked in the footer, ordered by `sort`.
    in_nav      boolean NOT NULL DEFAULT false,
    sort        integer NOT NULL DEFAULT 0,
    updated_by  uuid REFERENCES account (id) ON DELETE SET NULL,
    updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE download (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    title       text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 200),
    url         text NOT NULL CHECK (url ~ '^(https?://|/)' AND char_length(url) <= 2000),
    version     text NOT NULL DEFAULT '' CHECK (char_length(version) <= 50),
    size_bytes  bigint CHECK (size_bytes IS NULL OR size_bytes >= 0),
    sha256      text CHECK (sha256 IS NULL OR sha256 ~ '^[0-9a-f]{64}$'),
    note        text NOT NULL DEFAULT '' CHECK (char_length(note) <= 1000),
    sort        integer NOT NULL DEFAULT 0,
    updated_at  timestamptz NOT NULL DEFAULT now()
);

INSERT INTO role_permission (role_id, permission) VALUES ('gm', 'pages.manage');
