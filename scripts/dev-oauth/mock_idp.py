"""Local stand-in for Discord, Google, Apple, Steam, Stripe, PayPal, BTCPay and NOWPayments, for trying MidgardCP's
sign-in buttons, donations and donor roles without real apps.

Development only: it signs nobody, accepts every request and answers with fixed test people. Stripe: a checkout page
with a "Pay" button that marks the session paid, sends a signed `checkout.session.completed` to MidgardCP and returns
to the success URL; PayPal: an approval page that sends `CHECKOUT.ORDER.APPROVED` and returns with the order as
`token` (MidgardCP captures it); BTCPay: a checkout page that settles the invoice and sends a signed `InvoiceSettled`;
NOWPayments: a payment page that finishes a BTC payment and sends a signed IPN; Discord bot API under /bot (server
4242, the Discord test user is a member; GET /bot/debug shows who has which role). Started by scripts/dev-oauth.sh, which points MidgardCP's `endpoint_base` of every provider here.
"""
import base64
import hashlib
import hmac
import html
import json
import os
import time
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = int(os.environ.get("MOCK_IDP_PORT", "58111"))
BASE = f"http://127.0.0.1:{PORT}"
nonces: dict[str, str] = {}
sessions: dict[str, dict] = {}
orders: dict[str, dict] = {}
btc_invoices: dict[str, dict] = {}
np_invoices: dict[str, dict] = {}
np_payments: dict[str, dict] = {}
BTCPAY_HOOK = os.environ.get("MOCK_BTCPAY_HOOK", "http://127.0.0.1:8080/hooks/btcpay")
BTCPAY_SECRET = os.environ.get("MOCK_BTCPAY_WEBHOOK_SECRET", "")
NOWPAYMENTS_SECRET = os.environ.get("MOCK_NOWPAYMENTS_IPN_SECRET", "")
PAYPAL_HOOK = os.environ.get("MOCK_PAYPAL_HOOK", "http://127.0.0.1:8080/hooks/paypal")
STRIPE_HOOK = os.environ.get("MOCK_STRIPE_HOOK", "http://127.0.0.1:8080/hooks/stripe")
STRIPE_SECRET = os.environ.get("MOCK_STRIPE_WEBHOOK_SECRET", "")


def paypal_event(kind: str, resource: dict) -> None:
    """Delivers an event to MidgardCP; this stand-in's verify-webhook-signature confirms every delivery."""
    body = json.dumps({"id": f"WH-DEV-{time.time_ns()}", "event_type": kind, "resource": resource}).encode()
    headers = {"Content-Type": "application/json", "PayPal-Auth-Algo": "SHA256withRSA", "PayPal-Cert-Url": f"{BASE}/cert",
               "PayPal-Transmission-Id": str(time.time_ns()), "PayPal-Transmission-Sig": "dev",
               "PayPal-Transmission-Time": time.strftime("%Y-%m-%dT%H:%M:%SZ")}
    try:
        with urllib.request.urlopen(urllib.request.Request(PAYPAL_HOOK, data=body, headers=headers), timeout=10) as res:
            print(f"mock-idp: paypal webhook {kind} -> {res.status}", flush=True)
    except Exception as e:  # noqa: BLE001 - development stand-in
        print(f"mock-idp: paypal webhook {kind} failed: {e}", flush=True)


def stripe_event(kind: str, object_id: str) -> None:
    """Delivers an event to MidgardCP the way Stripe signs it: HMAC-SHA256 over `t.body`."""
    body = json.dumps({"id": f"evt_dev_{time.time_ns()}", "object": "event", "type": kind,
                       "data": {"object": {"id": object_id}}}).encode()
    t = str(int(time.time()))
    sig = hmac.new(STRIPE_SECRET.encode(), t.encode() + b"." + body, hashlib.sha256).hexdigest()
    req = urllib.request.Request(STRIPE_HOOK, data=body, method="POST",
                                 headers={"Content-Type": "application/json", "Stripe-Signature": f"t={t},v1={sig}"})
    try:
        with urllib.request.urlopen(req, timeout=10) as res:
            print(f"mock-idp: stripe webhook {kind} -> {res.status}", flush=True)
    except Exception as e:  # noqa: BLE001 - development stand-in
        print(f"mock-idp: stripe webhook {kind} failed: {e}", flush=True)


def post_json(url: str, body: bytes, headers: dict, what: str) -> None:
    req = urllib.request.Request(url, data=body, method="POST", headers={"Content-Type": "application/json", **headers})
    try:
        with urllib.request.urlopen(req, timeout=10) as res:
            print(f"mock-idp: {what} -> {res.status}", flush=True)
    except Exception as e:  # noqa: BLE001 - development stand-in
        print(f"mock-idp: {what} failed: {e}", flush=True)


def btcpay_event(kind: str, invoice: dict) -> None:
    """BTCPay's way: `BTCPay-Sig: sha256=<hex HMAC-SHA256 of the raw body>`."""
    body = json.dumps({"deliveryId": f"dev{time.time_ns()}", "webhookId": "devhook", "originalDeliveryId": "",
                       "isRedelivery": False, "type": kind, "timestamp": int(time.time()), "storeId": invoice["storeId"],
                       "invoiceId": invoice["id"], "metadata": invoice["metadata"]}, indent=2).encode()
    sig = hmac.new(BTCPAY_SECRET.encode(), body, hashlib.sha256).hexdigest()
    post_json(BTCPAY_HOOK, body, {"BTCPay-Sig": f"sha256={sig}"}, f"btcpay webhook {kind}")


def js_number(v):
    """JavaScript has one number type: NOWPayments (Node) writes 10.0 as 10."""
    return int(v) if isinstance(v, float) and v.is_integer() else v


def nowpayments_ipn(url: str, payment: dict) -> None:
    """NOWPayments' way: HMAC-SHA512 over the body with sorted keys, written like JSON.stringify."""
    signed = json.dumps(payment, separators=(",", ":"), sort_keys=True, ensure_ascii=False)
    sig = hmac.new(NOWPAYMENTS_SECRET.encode(), signed.encode(), hashlib.sha512).hexdigest()
    post_json(url, json.dumps(payment).encode(), {"x-nowpayments-sig": sig}, f"nowpayments ipn {payment['payment_status']}")


def redirect(handler: BaseHTTPRequestHandler, location: str) -> None:
    handler.send_response(303)
    handler.send_header("Location", location)
    handler.send_header("Content-Length", "0")
    handler.end_headers()


GUILD = "4242"
GUILD_ROLES = [
    {"id": GUILD, "name": "@everyone", "position": 0, "permissions": "0", "managed": False, "color": 0},
    {"id": "4300", "name": "DevBot", "position": 5, "permissions": str(1 << 28), "managed": True, "color": 0},
    {"id": "4301", "name": "Patron", "position": 4, "permissions": "0", "managed": False, "color": 0xF1C40F},
    {"id": "4302", "name": "Supporter", "position": 3, "permissions": "0", "managed": False, "color": 0x3498DB},
    {"id": "4303", "name": "Moderator", "position": 6, "permissions": "0", "managed": False, "color": 0xE74C3C},
]
guild_members: dict[str, set] = {"9001": set()}

DISCORD = {"id": "9001", "username": "dina", "global_name": "Dina (Discord)", "email": "dina-discord@dev.test", "verified": True}


def jwt(claims: dict) -> str:
    enc = lambda v: base64.urlsafe_b64encode(json.dumps(v).encode()).rstrip(b"=").decode()
    return f"{enc({'alg': 'none'})}.{enc(claims)}.sig"


def page(name: str, body: str, intro: str = "MidgardCP asks to sign you in.") -> str:
    return (f"<!doctype html><html><head><meta charset='utf-8'></head>"
            f"<body style='font-family:system-ui;max-width:420px;margin:60px auto'>"
            f"<h2>{name} (dev stand-in)</h2><p>{intro}</p>{body}</body></html>")


class Handler(BaseHTTPRequestHandler):
    def reply(self, status: int, body: str, ctype: str = "application/json") -> None:
        data = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def links(self, name: str, ok: str, cancel: str) -> None:
        self.reply(200, page(name, f"<a id='ok' href='{html.escape(ok)}'>Authorize</a> · "
                                   f"<a id='deny' href='{html.escape(cancel)}'>Cancel</a>"), "text/html")

    def do_GET(self) -> None:
        url = urllib.parse.urlparse(self.path)
        q = dict(urllib.parse.parse_qsl(url.query))
        if url.path in ("/oauth2/authorize", "/o/oauth2/v2/auth"):
            nonces[q["state"]] = q.get("nonce", "")
            back = q["redirect_uri"]
            ok = back + "?" + urllib.parse.urlencode({"code": q["state"], "state": q["state"]})
            cancel = back + "?" + urllib.parse.urlencode({"error": "access_denied", "state": q["state"]})
            self.links("Discord" if url.path.startswith("/oauth2") else "Google", ok, cancel)
        elif url.path == "/auth/authorize":
            # Apple answers with a form POST (response_mode=form_post); the name comes only with the first sign-in.
            nonces[q["state"]] = q.get("nonce", "")
            user = json.dumps({"name": {"firstName": "Ada", "lastName": "Apple"}, "email": "ada@privaterelay.appleid.com"})
            fields = {"code": q["state"], "state": q["state"], "user": user}
            hidden = "".join(f"<input type='hidden' name='{k}' value='{html.escape(v)}'>" for k, v in fields.items())
            action = html.escape(q["redirect_uri"])
            self.reply(200, page("Apple",
                f"<form method='post' action='{action}'>{hidden}<button id='ok'>Continue</button></form>"
                f"<form method='post' action='{action}'><input type='hidden' name='state' value='{html.escape(q['state'])}'>"
                f"<input type='hidden' name='error' value='user_cancelled_authorize'><button id='deny'>Cancel</button></form>"),
                "text/html")
        elif url.path == "/openid/login":
            back = q["openid.return_to"]
            claimed = f"{BASE}/openid/id/76561198000000077"
            answer = {"openid.ns": "http://specs.openid.net/auth/2.0", "openid.mode": "id_res",
                      "openid.op_endpoint": f"{BASE}/openid/login", "openid.claimed_id": claimed,
                      "openid.identity": claimed, "openid.return_to": back,
                      "openid.response_nonce": time.strftime("%Y-%m-%dT%H:%M:%SZ") + "dev", "openid.assoc_handle": "1",
                      "openid.signed": "signed,op_endpoint,claimed_id,identity,return_to,response_nonce,assoc_handle",
                      "openid.sig": "ZGV2"}
            self.links("Steam", back + "&" + urllib.parse.urlencode(answer), back + "&openid.mode=cancel")
        elif url.path.startswith("/v1/checkout/sessions/"):
            s = sessions.get(url.path.rsplit("/", 1)[1])
            self.reply(200 if s else 404, json.dumps(s or {}))
        elif url.path.startswith("/v2/checkout/orders/"):
            o = orders.get(url.path.rsplit("/", 1)[1])
            self.reply(200 if o else 404, json.dumps(o or {}))
        elif url.path.startswith("/v2/payments/captures/"):
            cid = url.path.rsplit("/", 1)[1]
            cap = next((c for o in orders.values() for u in o["purchase_units"]
                        for c in u.get("payments", {}).get("captures", []) if c["id"] == cid), None)
            self.reply(200 if cap else 404, json.dumps(cap or {}))
        elif url.path.startswith("/paypal/approve/"):
            o = orders.get(url.path.rsplit("/", 1)[1])
            if not o:
                return self.reply(404, "{}")
            amount = o["purchase_units"][0]["amount"]
            label = f"{amount['value']} {amount['currency_code']}"
            self.reply(200, page("PayPal",
                f"<p>{html.escape(o['purchase_units'][0].get('description', ''))} – <b>{label}</b></p>"
                f"<form method='post'><button id='ok'>Pay {label} with PayPal</button></form>"
                f"<p><a id='deny' href='{html.escape(o['cancel_url'])}'>Cancel and return</a></p>",
                "A test payment; no money moves."), "text/html")
        elif url.path.startswith("/stripe/pay/"):
            s = sessions.get(url.path.rsplit("/", 1)[1])
            if not s:
                return self.reply(404, "{}")
            amount = f"{s['amount_total'] / 100:.2f} {s['currency'].upper()}"
            self.reply(200, page("Stripe Checkout",
                f"<p>{html.escape(s['name'])} – <b>{amount}</b></p>"
                f"<form method='post'><button id='ok'>Pay {amount}</button></form>"
                f"<p><a id='deny' href='{html.escape(s['cancel_url'])}'>Back</a></p>",
                "A test payment; no money moves."), "text/html")
        elif url.path.startswith("/api/v1/stores/") and "/invoices/" in url.path:
            inv = btc_invoices.get(url.path.rsplit("/", 1)[1])
            self.reply(200 if inv else 404, json.dumps(inv or {}))
        elif url.path.startswith("/btcpay/i/"):
            inv = btc_invoices.get(url.path.rsplit("/", 1)[1])
            if not inv:
                return self.reply(404, "{}")
            label = f"{inv['amount']} {inv['currency']}"
            self.reply(200, page("BTCPay Server",
                f"<p>{html.escape(inv['metadata'].get('itemDesc', ''))} – <b>{label}</b></p>"
                f"<form method='post'><button id='ok'>Pay {label} in BTC</button></form>",
                "A test invoice; no coins move."), "text/html")
        elif url.path.startswith("/v1/payment/"):
            pay = np_payments.get(url.path.rsplit("/", 1)[1])
            self.reply(200 if pay else 404, json.dumps(pay or {}))
        elif url.path.startswith("/np/i/"):
            inv = np_invoices.get(url.path.rsplit("/", 1)[1])
            if not inv:
                return self.reply(404, "{}")
            label = f"{inv['price_amount']} {inv['price_currency'].upper()}"
            self.reply(200, page("NOWPayments",
                f"<p>{html.escape(inv.get('order_description', ''))} – <b>{label}</b></p>"
                f"<form method='post'><button id='ok'>Pay {label} in BTC</button></form>"
                f"<p><a id='deny' href='{html.escape(inv['cancel_url'])}'>Cancel</a></p>",
                "A test invoice; no coins move."), "text/html")
        elif url.path == "/bot/users/@me":
            self.reply(200, json.dumps({"id": "4299", "username": "DevBot", "bot": True}))
        elif url.path == f"/bot/guilds/{GUILD}/members/4299":
            self.reply(200, json.dumps({"roles": ["4300"]}))
        elif url.path == f"/bot/guilds/{GUILD}/roles":
            self.reply(200, json.dumps(GUILD_ROLES))
        elif url.path == "/bot/debug":
            self.reply(200, json.dumps({k: sorted(v) for k, v in guild_members.items()}))
        elif url.path == "/api/users/@me":
            self.reply(200, json.dumps(DISCORD))
        elif url.path.startswith("/api/users/@me/guilds/"):
            self.reply(200, "{}")
        else:
            self.reply(404, "{}")

    def do_POST(self) -> None:
        raw = self.rfile.read(int(self.headers.get("Content-Length", 0))).decode()
        if self.path == "/v2/checkout/orders":
            b = json.loads(raw)
            oid = f"DEVORDER{len(orders) + 1}"
            ctx = b["payment_source"]["paypal"]["experience_context"]
            orders[oid] = {"id": oid, "status": "PAYER_ACTION_REQUIRED", "purchase_units": b["purchase_units"],
                           "return_url": ctx["return_url"], "cancel_url": ctx["cancel_url"]}
            return self.reply(200, json.dumps({"id": oid, "status": "PAYER_ACTION_REQUIRED", "links": [
                {"rel": "payer-action", "href": f"{BASE}/paypal/approve/{oid}", "method": "GET"}]}))
        if self.path.startswith("/v2/checkout/orders/") and self.path.endswith("/capture"):
            o = orders.get(self.path.split("/")[4])
            if not o or o["status"] != "APPROVED":
                issue = "ORDER_ALREADY_CAPTURED" if o and o["status"] == "COMPLETED" else "PAYER_ACTION_REQUIRED"
                return self.reply(422, json.dumps({"details": [{"issue": issue}]}))
            unit = o["purchase_units"][0]
            unit["payments"] = {"captures": [{"id": f"DEVCAP{o['id'][8:]}", "status": "COMPLETED", "amount": unit["amount"],
                                              "supplementary_data": {"related_ids": {"order_id": o["id"]}}}]}
            o["status"] = "COMPLETED"
            return self.reply(201, json.dumps(o))
        if self.path.startswith("/api/v1/stores/") and self.path.endswith("/invoices"):
            b = json.loads(raw)
            iid = f"DEVINV{len(btc_invoices) + 1}"
            btc_invoices[iid] = {"id": iid, "storeId": self.path.split("/")[4], "amount": b["amount"],
                                 "currency": b["currency"], "status": "New", "additionalStatus": "None",
                                 "metadata": b.get("metadata", {}), "checkout": b.get("checkout", {}),
                                 "checkoutLink": f"{BASE}/btcpay/i/{iid}"}
            return self.reply(200, json.dumps(btc_invoices[iid]))
        if self.path.startswith("/btcpay/i/"):
            inv = btc_invoices.get(self.path.rsplit("/", 1)[1])
            if not inv:
                return self.reply(404, "{}")
            inv["status"] = "Settled"
            btcpay_event("InvoiceSettled", inv)
            return redirect(self, inv["checkout"]["redirectURL"].replace("{InvoiceId}", inv["id"]))
        if self.path == "/v1/invoice":
            b = json.loads(raw)
            iid = str(5_000_000_000 + len(np_invoices) + 1)
            np_invoices[iid] = {**b, "id": iid}
            return self.reply(200, json.dumps({"id": iid, "order_id": b["order_id"],
                                               "invoice_url": f"{BASE}/np/i/{iid}"}))
        if self.path.startswith("/np/i/"):
            inv = np_invoices.get(self.path.rsplit("/", 1)[1])
            if not inv:
                return self.reply(404, "{}")
            pid = str(6_000_000_000 + len(np_payments) + 1)
            np_payments[pid] = {"payment_id": int(pid), "invoice_id": int(inv["id"]), "payment_status": "finished",
                                "pay_address": "bc1qdev", "price_amount": js_number(inv["price_amount"]),
                                "price_currency": inv["price_currency"], "pay_amount": 0.0001, "actually_paid": 0.0001,
                                "pay_currency": "btc", "order_id": inv["order_id"],
                                "order_description": inv.get("order_description"), "purchase_id": pid,
                                "outcome_amount": 0.0001, "outcome_currency": "btc"}
            nowpayments_ipn(inv["ipn_callback_url"], np_payments[pid])
            return redirect(self, inv["success_url"])
        if self.path == "/v1/notifications/verify-webhook-signature":
            return self.reply(200, json.dumps({"verification_status": "SUCCESS"}))
        if self.path.startswith("/paypal/approve/"):
            o = orders.get(self.path.rsplit("/", 1)[1])
            if not o:
                return self.reply(404, "{}")
            o["status"] = "APPROVED"
            paypal_event("CHECKOUT.ORDER.APPROVED", {"id": o["id"], "status": "APPROVED"})
            sep = "&" if "?" in o["return_url"] else "?"
            self.send_response(303)
            self.send_header("Location", f"{o['return_url']}{sep}token={o['id']}&PayerID=DEVPAYER")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        form = dict(urllib.parse.parse_qsl(raw))
        nonce = nonces.pop(form.get("code", ""), "")
        exp = int(time.time()) + 600
        if self.path == "/v1/oauth2/token":
            self.reply(200, json.dumps({"access_token": "dev", "token_type": "Bearer", "expires_in": 32400}))
        elif self.path == "/v1/checkout/sessions":
            sid = f"cs_dev_{len(sessions) + 1}"
            sessions[sid] = {"id": sid, "payment_status": "unpaid", "status": "open",
                             "amount_total": int(form["line_items[0][price_data][unit_amount]"]),
                             "currency": form["line_items[0][price_data][currency]"],
                             "client_reference_id": form["client_reference_id"], "payment_intent": None,
                             "name": form["line_items[0][price_data][product_data][name]"],
                             "success_url": form["success_url"], "cancel_url": form["cancel_url"]}
            self.reply(200, json.dumps({"id": sid, "url": f"{BASE}/stripe/pay/{sid}"}))
        elif self.path.startswith("/stripe/pay/"):
            s = sessions.get(self.path.rsplit("/", 1)[1])
            if not s:
                return self.reply(404, "{}")
            s.update(payment_status="paid", status="complete", payment_intent=f"pi_dev_{s['id'][7:]}")
            stripe_event("checkout.session.completed", s["id"])
            self.send_response(303)
            self.send_header("Location", s["success_url"].replace("{CHECKOUT_SESSION_ID}", s["id"]))
            self.send_header("Content-Length", "0")
            self.end_headers()
        elif self.path == "/api/oauth2/token":
            self.reply(200, json.dumps({"access_token": "dev", "token_type": "Bearer"}))
        elif self.path == "/token":
            claims = {"iss": "https://accounts.google.com", "aud": form.get("client_id"), "sub": "google-dev-1",
                      "email": "gina-google@dev.test", "email_verified": True, "name": "Gina (Google)", "exp": exp,
                      "nonce": nonce}
            self.reply(200, json.dumps({"id_token": jwt(claims)}))
        elif self.path == "/auth/token":
            claims = {"iss": "https://appleid.apple.com", "aud": form.get("client_id"), "sub": "001234.apple-dev.0001",
                      "email": "ada@privaterelay.appleid.com", "email_verified": "true", "exp": exp, "nonce": nonce}
            self.reply(200, json.dumps({"id_token": jwt(claims)}))
        elif self.path == "/openid/login":
            self.reply(200, "ns:http://specs.openid.net/auth/2.0\nis_valid:true\n", "text/plain")
        else:
            self.reply(404, "{}")

    def bot_role(self, give: bool) -> None:
        parts = urllib.parse.urlparse(self.path).path.split("/")
        # /bot/guilds/{guild}/members/{user}/roles/{role}
        if len(parts) != 8 or parts[1:3] != ["bot", "guilds"] or parts[3] != GUILD:
            return self.reply(404, json.dumps({"code": 10004, "message": "Unknown Guild"}))
        user, role = parts[5], parts[7]
        if role not in {r["id"] for r in GUILD_ROLES}:
            return self.reply(404, json.dumps({"code": 10011, "message": "Unknown Role"}))
        if user not in guild_members:
            return self.reply(404, json.dumps({"code": 10007, "message": "Unknown Member"}))
        (guild_members[user].add if give else guild_members[user].discard)(role)
        print(f"mock-idp: discord role {'+' if give else '-'}{role} for {user}", flush=True)
        self.send_response(204)
        self.end_headers()

    def do_PUT(self) -> None:
        self.bot_role(True)

    def do_DELETE(self) -> None:
        self.bot_role(False)

    def log_message(self, fmt: str, *args) -> None:
        print(f"mock-idp: {self.command} {self.path.split('?')[0]}", flush=True)


print(f"mock-idp: listening on {BASE}", flush=True)
ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
