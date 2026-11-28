-- Donations (module `donations`, docs/03-data-model.md §5): a payment buys a package of credits. The credits are
-- booked once (ledger idempotency key `donation:<id>`) after the provider's API confirms the payment; refunds and
-- chargebacks book them back as far as the balance allows, the rest is kept as `shortfall` for staff.
CREATE TABLE payment (
    id              uuid PRIMARY KEY,
    account_id      uuid NOT NULL REFERENCES account (id),
    provider        text NOT NULL CHECK (provider IN ('stripe', 'paypal', 'btcpay', 'nowpayments')),
    -- Stripe: the Checkout Session id; set once the provider created it.
    external_id     text,
    -- Stripe: the PaymentIntent id (refunds and disputes point to it).
    external_ref    text,
    package         text NOT NULL,
    -- Minor units (cents) in `currency` (ISO 4217, lower case).
    amount          bigint NOT NULL CHECK (amount > 0),
    currency        text NOT NULL CHECK (currency ~ '^[a-z]{3}$'),
    credits         bigint NOT NULL CHECK (credits > 0),
    state           text NOT NULL DEFAULT 'created' CHECK (state IN ('created', 'paid', 'failed', 'expired')),
    ledger_id       bigint REFERENCES ledger_entry (id),
    -- Refunded so far (minor units), and the dispute's status at the provider (`null` = none).
    refunded_amount bigint NOT NULL DEFAULT 0 CHECK (refunded_amount >= 0),
    dispute         text,
    -- Credits booked back so far, how many could not be (balance too low), and how many adjustments were booked.
    reversed        bigint NOT NULL DEFAULT 0 CHECK (reversed >= 0),
    shortfall       bigint NOT NULL DEFAULT 0 CHECK (shortfall >= 0),
    adjustments     integer NOT NULL DEFAULT 0,
    paid_at         timestamptz,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    UNIQUE (provider, external_id),
    CHECK ((state = 'paid') = (ledger_id IS NOT NULL))
);
CREATE INDEX payment_account ON payment (account_id, created_at DESC);
CREATE INDEX payment_ref ON payment (provider, external_ref);
CREATE INDEX payment_open ON payment (created_at) WHERE state = 'created';

-- Every authentic webhook delivery, once per event id (providers retry and may send an event twice).
CREATE TABLE webhook_event (
    provider    text NOT NULL,
    event_id    text NOT NULL,
    kind        text NOT NULL,
    payment_id  uuid REFERENCES payment (id),
    result      text,
    received_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (provider, event_id)
);
CREATE INDEX webhook_event_recent ON webhook_event (received_at DESC);
