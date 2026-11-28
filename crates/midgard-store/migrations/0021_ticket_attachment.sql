-- Screenshots on support tickets (docs/04-security.md §5): re-encoded to WebP by the server before they are stored.
-- An upload is a draft of its uploader (no ticket) until a message binds it, in the same transaction as the message.
-- Drafts nobody sends are deleted after a day; the rest goes with its ticket.
CREATE TABLE ticket_attachment (
    id          uuid PRIMARY KEY,
    uploader_id uuid REFERENCES account (id) ON DELETE SET NULL,
    ticket_id   bigint REFERENCES ticket (id) ON DELETE CASCADE,
    message_id  bigint REFERENCES ticket_message (id) ON DELETE CASCADE,
    width       integer NOT NULL,
    height      integer NOT NULL,
    bytes       bytea NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    CHECK ((ticket_id IS NULL) = (message_id IS NULL))
);
CREATE INDEX ticket_attachment_ticket ON ticket_attachment (ticket_id, message_id);
CREATE INDEX ticket_attachment_draft ON ticket_attachment (uploader_id, created_at) WHERE message_id IS NULL;
