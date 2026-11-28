-- Support tickets (docs/03-data-model.md §4). The owner comes only from the session (FluxCP #416). State:
-- `open` = waiting for staff, `answered` = staff replied, waiting for the player, `closed`.
CREATE TABLE ticket (
    id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account_id      uuid NOT NULL REFERENCES account (id),
    category        text NOT NULL CHECK (category IN ('account', 'bug', 'report', 'item', 'other')),
    subject         text NOT NULL CHECK (char_length(subject) BETWEEN 3 AND 120),
    realm_id        text,
    state           text NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'answered', 'closed')),
    assigned_to     uuid REFERENCES account (id) ON DELETE SET NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ticket_account ON ticket (account_id, updated_at DESC);
CREATE INDEX ticket_queue ON ticket (state, updated_at) WHERE state <> 'closed';

CREATE TABLE ticket_message (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    ticket_id   bigint NOT NULL REFERENCES ticket (id) ON DELETE CASCADE,
    author_id   uuid REFERENCES account (id) ON DELETE SET NULL,
    staff       boolean NOT NULL,
    -- Staff notes the player never sees.
    internal    boolean NOT NULL DEFAULT false,
    body        text NOT NULL CHECK (char_length(body) BETWEEN 1 AND 5000),
    created_at  timestamptz NOT NULL DEFAULT now(),
    CHECK (staff OR NOT internal)
);
CREATE INDEX ticket_message_ticket ON ticket_message (ticket_id, id);

INSERT INTO role_permission (role_id, permission) VALUES ('gm', 'tickets.manage'), ('support', 'tickets.manage')
    ON CONFLICT DO NOTHING;
