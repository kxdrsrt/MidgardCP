-- Moving from FluxCP (docs/05-features.md, "FluxCP-Import"): what was taken over, so a second run adds only what is
-- new, and FluxCP credit balances that wait until their game account is linked to a web account.
CREATE TABLE fluxcp_import (
    realm_id    text NOT NULL,
    kind        text NOT NULL CHECK (kind IN ('news', 'page')),
    source_id   text NOT NULL,
    target      text NOT NULL,
    imported_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (realm_id, kind, source_id)
);

CREATE TABLE fluxcp_credit (
    realm_id        text NOT NULL,
    game_account_id integer NOT NULL,
    balance         bigint NOT NULL CHECK (balance > 0),
    imported_at     timestamptz NOT NULL DEFAULT now(),
    -- Set once the balance is booked to this web account (ledger key `fluxcp:<realm>:<game account>`).
    claimed_by      uuid REFERENCES account (id) ON DELETE SET NULL,
    claimed_at      timestamptz,
    PRIMARY KEY (realm_id, game_account_id)
);
