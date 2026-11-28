-- News (docs/03-data-model.md): Markdown written by staff, rendered to sanitised HTML when saved.
-- `published_at` NULL = draft; in the future = scheduled. `realm_id` NULL = every realm.
CREATE TABLE news (
    id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    title         text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 200),
    body_md       text NOT NULL CHECK (char_length(body_md) <= 100000),
    body_html     text NOT NULL,
    realm_id      text,
    pinned        boolean NOT NULL DEFAULT false,
    published_at  timestamptz,
    author_id     uuid REFERENCES account (id) ON DELETE SET NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX news_public ON news (pinned DESC, published_at DESC) WHERE published_at IS NOT NULL;

INSERT INTO role_permission (role_id, permission) VALUES ('gm', 'news.manage');
