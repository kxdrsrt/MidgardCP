-- Site settings for the landing page (name, tagline, banner, links, highlights). One JSON document per key; the
-- server validates the shape. Permission `site.manage` is not given to built-in staff roles (administrators only).
CREATE TABLE site_setting (
    key         text PRIMARY KEY,
    value       jsonb NOT NULL,
    updated_by  uuid REFERENCES account (id) ON DELETE SET NULL,
    updated_at  timestamptz NOT NULL DEFAULT now()
);
