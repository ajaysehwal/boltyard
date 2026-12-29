"""An LNDhub server for one LND node on regtest: accounts that share the node's channels.

It speaks the API of BlueWallet's LndHub, with the answers of LndHub.go, for wallets such as ZEUS
and BlueWallet. It only needs Python. Everything it keeps is in one SQLite file.

The balance of an account is always added up from its entries and never stored, so nothing can be
counted twice.
"""

import base64
import hmac
import http.client
import json
import os
import secrets
import signal
import sqlite3
import ssl
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

NODE = os.environ["NODE"]
DATA = "/node/boltyard-lndhub"
PORT = 3000
# For Boltyard alone. It listens inside the container, where neither the host nor a tunnel gets.
ADMIN_PORT = 3001
NOBODY = 65534

# The only calls that the macaroon of the hub allows. It cannot open channels or move coins.
CALLS = [
    "/lnrpc.Lightning/GetInfo",
    "/lnrpc.Lightning/AddInvoice",
    "/lnrpc.Lightning/LookupInvoice",
    "/lnrpc.Lightning/DecodePayReq",
    "/invoicesrpc.Invoices/CancelInvoice",
    "/routerrpc.Router/SendPaymentV2",
    "/routerrpc.Router/TrackPaymentV2",
]

INVOICE_SECS = 24 * 60 * 60
PAYMENT_SECS = 60
ACCESS_SECS = 2 * 24 * 60 * 60
REFRESH_SECS = 7 * 24 * 60 * 60
MAX_SATS = 21_000_000 * 100_000_000
MAX_FUNDING = 100_000_000
# Anyone who reaches the hub can create accounts, because wallets do that.
MAX_ACCOUNTS = 1000
MAX_BODY = 64 * 1024
MAX_LIST = 1000

NOT_FOUND = 5
ALREADY_EXISTS = 6

SCHEMA = """
CREATE TABLE IF NOT EXISTS accounts (
    id INTEGER PRIMARY KEY,
    login TEXT NOT NULL UNIQUE,
    password TEXT NOT NULL,
    label TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS tokens (
    token TEXT PRIMARY KEY,
    account INTEGER NOT NULL REFERENCES accounts (id),
    kind TEXT NOT NULL,
    expires_at INTEGER NOT NULL
);
-- Sats that Boltyard gave to an account.
CREATE TABLE IF NOT EXISTS funding (
    id INTEGER PRIMARY KEY,
    account INTEGER NOT NULL REFERENCES accounts (id),
    sats INTEGER NOT NULL CHECK (sats > 0),
    created_at INTEGER NOT NULL
);
-- `sats` is what was asked for, and then what was paid.
CREATE TABLE IF NOT EXISTS invoices (
    id INTEGER PRIMARY KEY,
    account INTEGER NOT NULL REFERENCES accounts (id),
    hash TEXT NOT NULL UNIQUE,
    preimage TEXT NOT NULL,
    bolt11 TEXT NOT NULL,
    memo TEXT NOT NULL,
    sats INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('open', 'settled', 'expired')),
    created_at INTEGER NOT NULL,
    settled_at INTEGER
);
CREATE INDEX IF NOT EXISTS invoices_of ON invoices (account, state);
-- `fee` is the most it may be while the payment is pending, and then what it was.
CREATE TABLE IF NOT EXISTS payments (
    id INTEGER PRIMARY KEY,
    account INTEGER NOT NULL REFERENCES accounts (id),
    hash TEXT NOT NULL,
    preimage TEXT,
    memo TEXT NOT NULL,
    sats INTEGER NOT NULL CHECK (sats > 0),
    fee INTEGER NOT NULL CHECK (fee >= 0),
    state TEXT NOT NULL CHECK (state IN ('pending', 'settled', 'failed')),
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS payments_of ON payments (account, state);
-- Two payments of one invoice could not be told apart in LND.
CREATE UNIQUE INDEX IF NOT EXISTS payments_once ON payments (hash) WHERE state != 'failed';
"""


class HubError(Exception):
    """What a wallet gets as the answer. The numbers are those of LndHub."""

    def __init__(self, message, code=8, status=400):
        super().__init__(message)
        self.code = code
        self.status = status


class LndError(Exception):
    """LND refused a call."""

    def __init__(self, message, code):
        super().__init__(message)
        self.code = code


class Lnd:
    def __init__(self, certificate):
        # The name in the certificate is the one the node had at first, which can change. Only this
        # very certificate is trusted, so the name does not matter.
        self.tls = ssl.create_default_context(cadata=certificate)
        self.tls.check_hostname = False
        self.tls.verify_flags &= ~ssl.VERIFY_X509_STRICT
        self.macaroon = None

    def call(self, method, path, body=None, wait=15):
        """The first answer. Raises `OSError` or `HTTPException` if LND cannot be reached."""
        connection = http.client.HTTPSConnection(NODE, 8080, context=self.tls, timeout=wait)
        try:
            data = None if body is None else json.dumps(body)
            headers = {"Grpc-Metadata-macaroon": self.macaroon}
            connection.request(method, path, data, headers)
            line = connection.getresponse().readline()
        finally:
            connection.close()
        try:
            answer = json.loads(line)
        except ValueError:
            raise http.client.BadStatusLine("LND gave no answer") from None
        error = answer.get("error", answer)
        if isinstance(error, dict) and "message" in error and "code" in error:
            raise LndError(error["message"], error["code"])
        return answer.get("result", answer)

    def restrict(self):
        """Trades the admin macaroon for one that can do only what the hub needs."""
        permissions = [{"entity": "uri", "action": call} for call in CALLS]
        self.macaroon = self.call("POST", "/v1/macaroon", {"permissions": permissions})["macaroon"]


UNREACHABLE = (OSError, http.client.HTTPException)


def now():
    return int(time.time())


def whole(value):
    """A number of sats, which some wallets send as text."""
    if isinstance(value, str) and value.isascii() and value.isdigit() and len(value) < 20:
        value = int(value)
    if isinstance(value, bool) or not isinstance(value, int) or not 0 <= value <= MAX_SATS:
        raise HubError("Bad arguments")
    return value


def text(value, longest=639):
    if not isinstance(value, str) or len(value.encode("utf-8", "replace")) > longest:
        raise HubError("Bad arguments")
    return value


def up(msat):
    return (int(msat) + 999) // 1000


def node_buffer(hexadecimal):
    """How LndHub writes bytes, because it was made with Node.js."""
    return {"type": "Buffer", "data": list(bytes.fromhex(hexadecimal))}


class Hub:
    def __init__(self, lnd, path):
        self.lnd = lnd
        # Every use of the database is in here, also from several threads.
        self.lock = threading.RLock()
        self.db = sqlite3.connect(path, isolation_level=None, check_same_thread=False)
        self.db.row_factory = sqlite3.Row
        self.db.execute("PRAGMA foreign_keys = ON")
        self.db.executescript(SCHEMA)
        # Payments that a thread is waiting for.
        self.paying = set()

    def read(self, sql, *values):
        with self.lock:
            return self.db.execute(sql, values).fetchall()

    def write(self, sql, *values):
        with self.lock:
            return self.db.execute(sql, values).lastrowid

    # Accounts

    def create(self, label=""):
        login, password = secrets.token_hex(10), secrets.token_hex(10)
        with self.lock:
            if self.read("SELECT count(*) FROM accounts")[0][0] >= MAX_ACCOUNTS:
                raise HubError("this hub has too many accounts")
            self.write(
                "INSERT INTO accounts (login, password, label, created_at) VALUES (?, ?, ?, ?)",
                login, password, label, now(),
            )
        return {"login": login, "password": password}

    def log_in(self, body):
        if refresh := body.get("refresh_token"):
            account = self.account(refresh, "refresh")
        else:
            login, password = body.get("login"), body.get("password")
            if not isinstance(login, str) or not isinstance(password, str):
                raise HubError("Bad arguments")
            found = self.read("SELECT id, password FROM accounts WHERE login = ?", login)
            right = found[0]["password"] if found else secrets.token_hex(10)
            if not hmac.compare_digest(right.encode(), password.encode("utf-8", "replace")):
                raise HubError("bad auth", 1, 401)
            account = found[0]["id"]
        tokens = {}
        self.write("DELETE FROM tokens WHERE expires_at < ?", now())
        for kind, secs in ("access", ACCESS_SECS), ("refresh", REFRESH_SECS):
            token = tokens[f"{kind}_token"] = secrets.token_hex(20)
            self.write("INSERT INTO tokens VALUES (?, ?, ?, ?)", token, account, kind, now() + secs)
        return tokens

    def account(self, token, kind="access"):
        found = isinstance(token, str) and self.read(
            "SELECT account FROM tokens WHERE token = ? AND kind = ? AND expires_at >= ?",
            token, kind, now(),
        )
        if not found:
            raise HubError("bad auth", 1, 401)
        return found[0]["account"]

    def balance(self, account):
        """Without what pending payments may still cost."""
        return self.read(
            """SELECT (SELECT ifnull(sum(sats), 0) FROM funding WHERE account = ?1)
                + (SELECT ifnull(sum(sats), 0) FROM invoices WHERE account = ?1 AND state = 'settled')
                - (SELECT ifnull(sum(sats + fee), 0) FROM payments
                    WHERE account = ?1 AND state != 'failed')""",
            account,
        )[0][0]

    def accounts(self):
        self.refresh()
        return [
            {
                "login": row["login"],
                "password": row["password"],
                "label": row["label"],
                "balance_sat": self.balance(row["id"]),
            }
            for row in self.read("SELECT * FROM accounts ORDER BY id")
        ]

    def fund(self, login, sats):
        if not 0 < sats <= MAX_FUNDING:
            raise HubError(f"an account gets between 1 and {MAX_FUNDING} sats at once")
        found = self.read("SELECT id FROM accounts WHERE login = ?", login)
        if not found:
            raise HubError(f"there is no account `{login}`")
        self.write(
            "INSERT INTO funding (account, sats, created_at) VALUES (?, ?, ?)",
            found[0]["id"], sats, now(),
        )

    # What LND knows

    def refresh(self, account=None):
        """Catches up with LND: invoices that were paid, and payments nobody waited for.

        Without LND the hub goes on with what it knows.
        """
        who = "" if account is None else " AND account = ?"
        values = () if account is None else (account,)
        try:
            for invoice in self.read(
                f"SELECT id, hash FROM invoices WHERE state = 'open'{who}", *values
            ):
                self.refresh_invoice(invoice)
            with self.lock:
                unknown = [
                    payment
                    for payment in self.read(
                        f"SELECT id, hash FROM payments WHERE state = 'pending'{who}", *values
                    )
                    if payment["id"] not in self.paying
                ]
            for payment in unknown:
                self.find_out(payment["id"], payment["hash"])
        except UNREACHABLE:
            pass

    def refresh_invoice(self, invoice):
        try:
            found = self.lnd.call("GET", f"/v1/invoice/{invoice['hash']}")
        except LndError as error:
            if error.code != NOT_FOUND:
                return
            found = {"state": "CANCELED"}
        # Only while it is open, because it can have been paid by another account meanwhile.
        if found["state"] == "SETTLED":
            self.write(
                """UPDATE invoices SET state = 'settled', sats = ?, settled_at = ?
                    WHERE id = ? AND state = 'open'""",
                int(found["amt_paid_msat"]) // 1000, int(found["settle_date"]), invoice["id"],
            )
        elif found["state"] == "CANCELED":
            self.write(
                "UPDATE invoices SET state = 'expired' WHERE id = ? AND state = 'open'",
                invoice["id"],
            )

    # Invoices

    def add_invoice(self, account, body):
        sats, memo = whole(body.get("amt", 0)), text(body.get("memo") or "")
        request = {"value": str(sats), "memo": memo, "expiry": str(INVOICE_SECS)}
        # Known here too, so that an account can prove that it paid another one.
        preimage = secrets.token_bytes(32)
        request["r_preimage"] = base64.b64encode(preimage).decode()
        if hashed := body.get("description_hash"):
            try:
                described = bytes.fromhex(text(hashed))
            except ValueError:
                raise HubError("Bad arguments") from None
            if len(described) != 32:
                raise HubError("Bad arguments")
            request["description_hash"] = base64.b64encode(described).decode()
        made = self.lnd.call("POST", "/v1/invoices", request)
        payment_hash = base64.b64decode(made["r_hash"]).hex()
        self.write(
            """INSERT INTO invoices (account, hash, preimage, bolt11, memo, sats, state, created_at)
                VALUES (?, ?, ?, ?, ?, ?, 'open', ?)""",
            account, payment_hash, preimage.hex(), made["payment_request"], memo, sats, now(),
        )
        return {
            "r_hash": payment_hash,
            "payment_request": made["payment_request"],
            "pay_req": made["payment_request"],
        }

    def decode(self, bolt11):
        bolt11 = text(bolt11, 8000).strip().lower().removeprefix("lightning:")
        if not (bolt11.isascii() and bolt11.isalnum()):
            raise HubError("Bad arguments")
        try:
            return bolt11, self.lnd.call("GET", f"/v1/payreq/{bolt11}")
        except LndError as error:
            raise HubError(f"this invoice cannot be used: {error}") from None

    # Payments

    def pay(self, account, body):
        bolt11, asked = self.decode(body.get("invoice"))
        if int(asked["timestamp"]) + int(asked["expiry"]) < now():
            raise HubError("invoice expired", 2)
        fixed = up(asked["num_msat"])
        sats = fixed or whole(body.get("amount") or 0)
        if sats == 0:
            raise HubError("this invoice has no amount, so the payment needs one")
        self.refresh(account)
        payment_hash, memo = asked["payment_hash"], asked.get("description", "")
        own = self.read("SELECT id FROM invoices WHERE hash = ?", payment_hash)
        if own:
            preimage, fee = self.pay_account(account, own[0]["id"], payment_hash, sats, memo), 0
        else:
            limit = None if fixed else sats
            preimage, fee = self.pay_node(account, bolt11, payment_hash, sats, limit, memo)
        return {
            "payment_hash": node_buffer(payment_hash),
            "payment_request": bolt11,
            "pay_req": bolt11,
            "num_satoshis": sats,
            "description": memo,
            "description_hash": asked.get("description_hash", ""),
            "destination": asked["destination"],
            "payment_error": "",
            "payment_preimage": node_buffer(preimage),
            "payment_route": {"total_amt": sats + fee, "total_fees": fee},
        }

    def reserve(self, account, payment_hash, sats, most_fee, memo, state):
        """Takes the sats out of the account before anything is sent. Needs the lock."""
        spare = self.balance(account) - sats
        if spare < 0:
            raise HubError("not enough balance", 2)
        # Rather a lower limit for the fee than an account that can never be emptied.
        fee = min(most_fee, spare)
        try:
            payment = self.write(
                """INSERT INTO payments (account, hash, memo, sats, fee, state, created_at)
                    VALUES (?, ?, ?, ?, ?, ?, ?)""",
                account, payment_hash, memo, sats, fee, state, now(),
            )
        except sqlite3.IntegrityError:
            raise HubError("this invoice was already paid, or is being paid", 10) from None
        return payment, fee

    def pay_account(self, account, invoice, payment_hash, sats, memo):
        """Pays another account of this hub. LND is not involved, and there is no fee."""
        with self.lock:
            asked = self.read("SELECT * FROM invoices WHERE id = ?", invoice)[0]
            if asked["state"] != "open":
                raise HubError("this invoice was already paid, or has expired", 10)
            if self.balance(account) < sats:
                raise HubError("not enough balance", 2)
            # First, so that nobody can pay it through LND as well. This fails if somebody did.
            try:
                cancel = {"payment_hash": base64.b64encode(bytes.fromhex(payment_hash)).decode()}
                self.lnd.call("POST", "/v2/invoices/cancel", cancel)
            except LndError as error:
                raise HubError(f"this invoice cannot be paid any more: {error}", 10) from None
            self.db.execute("BEGIN")
            try:
                payment, _ = self.reserve(account, payment_hash, sats, 0, memo, "settled")
                self.write(
                    "UPDATE payments SET preimage = ? WHERE id = ?", asked["preimage"], payment
                )
                self.write(
                    "UPDATE invoices SET state = 'settled', sats = ?, settled_at = ? WHERE id = ?",
                    sats, now(), invoice,
                )
                self.db.execute("COMMIT")
            except BaseException:
                self.db.execute("ROLLBACK")
                raise
        return asked["preimage"]

    def pay_node(self, account, bolt11, payment_hash, sats, amount, memo):
        with self.lock:
            most_fee = max(10, sats // 100)
            payment, fee = self.reserve(account, payment_hash, sats, most_fee, memo, "pending")
            self.paying.add(payment)
        try:
            request = {
                "payment_request": bolt11,
                "timeout_seconds": PAYMENT_SECS,
                "fee_limit_sat": str(fee),
                "max_parts": 16,
                "no_inflight_updates": True,
            }
            if amount is not None:
                request["amt"] = str(amount)
            problem = None
            try:
                result = self.lnd.call("POST", "/v2/router/send", request, PAYMENT_SECS + 30)
                self.finish(payment, result)
            except LndError as error:
                problem = str(error)
                if error.code == ALREADY_EXISTS:
                    # Paid by the node itself, so what LND knows is not about this payment.
                    self.fail(payment)
                else:
                    self.find_out(payment, payment_hash)
            except UNREACHABLE:
                # It may be on its way. The next look at the account finds out.
                pass
        finally:
            self.paying.discard(payment)
        done = self.read("SELECT * FROM payments WHERE id = ?", payment)[0]
        if done["state"] == "settled":
            return done["preimage"], done["fee"]
        if done["state"] == "pending":
            raise HubError("no answer from the node. The payment may still be on its way", 10)
        if problem is None:
            reason = result.get("failure_reason", "").removeprefix("FAILURE_REASON_")
            problem = reason.replace("_", " ").lower()
        raise HubError(f"Payment failed: {problem}", 10)

    def find_out(self, payment, payment_hash):
        """What became of a payment that nobody got the answer to."""
        name = base64.urlsafe_b64encode(bytes.fromhex(payment_hash)).decode()
        try:
            self.finish(payment, self.lnd.call("GET", f"/v2/router/track/{name}", wait=5))
        except LndError as error:
            if error.code == NOT_FOUND:
                # It never left.
                self.fail(payment)
        except UNREACHABLE:
            pass

    def finish(self, payment, result):
        if result["status"] == "SUCCEEDED":
            self.write(
                """UPDATE payments SET state = 'settled', fee = ?, preimage = ?
                    WHERE id = ? AND state = 'pending'""",
                up(result["fee_msat"]), result["payment_preimage"], payment,
            )
        elif result["status"] == "FAILED":
            self.fail(payment)

    def fail(self, payment):
        self.write(
            "UPDATE payments SET state = 'failed' WHERE id = ? AND state = 'pending'", payment
        )

    # Lists

    def sent(self, account, query):
        rows = self.read(
            """SELECT * FROM payments WHERE account = ? AND state = 'settled'
                ORDER BY id DESC LIMIT ? OFFSET ?""",
            account, *page(query),
        )
        return [
            {
                "r_hash": node_buffer(row["hash"]),
                "payment_hash": node_buffer(row["hash"]),
                "payment_preimage": row["preimage"],
                "value": row["sats"],
                "type": "paid_invoice",
                "fee": row["fee"],
                "timestamp": row["created_at"],
                "memo": row["memo"],
                "keysend": False,
                "custom_records": None,
            }
            for row in rows
        ]

    def received(self, account, query):
        rows = self.read(
            "SELECT * FROM invoices WHERE account = ? ORDER BY id DESC LIMIT ? OFFSET ?",
            account, *page(query),
        )
        return [
            {
                "r_hash": node_buffer(row["hash"]),
                "payment_hash": row["hash"],
                "payment_request": row["bolt11"],
                "description": row["memo"],
                "pay_req": row["bolt11"],
                "timestamp": row["created_at"],
                "type": "user_invoice",
                "expire_time": INVOICE_SECS,
                "amt": row["sats"],
                "ispaid": row["state"] == "settled",
                "keysend": False,
                "custom_records": None,
            }
            for row in rows
        ]

    def is_paid(self, account, payment_hash):
        found = self.read(
            "SELECT state FROM invoices WHERE account = ? AND hash = ?", account, payment_hash
        )
        if not found:
            raise HubError("Bad arguments")
        return {"paid": found[0]["state"] == "settled"}


def page(query):
    def number(name, default):
        value = query.get(name, [""])[0]
        return int(value) if value.isascii() and value.isdigit() and len(value) < 10 else default

    return min(number("limit", MAX_LIST), MAX_LIST), number("offset", 0)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    # For connections that stay open without a request.
    timeout = 60

    def log_message(self, *_):
        """Nothing, because requests hold logins."""

    def do_GET(self):
        self.answer("GET")

    def do_POST(self):
        self.answer("POST")

    def do_OPTIONS(self):
        self.reply(200, {})

    def answer(self, method):
        try:
            status, answer = 200, self.route(method, urlsplit(self.path), self.body())
        except HubError as error:
            status = error.status
            answer = {"error": True, "code": error.code, "message": str(error)}
        except LndError as error:
            status, answer = 400, {"error": True, "code": 7, "message": f"LND refused: {error}"}
        except UNREACHABLE:
            status, answer = 500, {"error": True, "code": 6, "message": "LND cannot be reached"}
        except Exception as error:  # The hub goes on, and its log says what is wrong with it.
            print(f"cannot answer: {type(error).__name__}", flush=True)
            status, answer = 500, {"error": True, "code": 6, "message": "Something went wrong"}
        self.reply(status, answer)

    def body(self):
        size = self.headers.get("Content-Length", "0")
        if not (size.isascii() and size.isdigit()) or int(size) > MAX_BODY or "Transfer-Encoding" in self.headers:
            # What follows cannot be told apart from the next request.
            self.close_connection = True
            raise HubError("Bad arguments")
        raw = self.rfile.read(int(size))
        if not raw:
            return {}
        try:
            body = json.loads(raw)
        except (ValueError, RecursionError):
            body = None
        if not isinstance(body, dict):
            raise HubError("Bad arguments")
        return body

    def reply(self, status, answer):
        data = json.dumps(answer).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        # Wallets can be web pages. This gives them nothing without a login.
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "GET, POST")
        self.send_header(
            "Access-Control-Allow-Headers",
            "Authorization, Content-Type, Access-Control-Allow-Origin",
        )
        self.end_headers()
        self.wfile.write(data)


class WalletHandler(Handler):
    def route(self, method, url, body):
        hub = self.server.hub
        match method, url.path:
            case "GET", "/":
                return {"name": "Boltyard LNDhub"}
            case "POST", "/create":
                return hub.create()
            case "POST", "/auth":
                return hub.log_in(body)
        account = hub.account(self.headers.get("Authorization", "").removeprefix("Bearer "))
        query = parse_qs(url.query)
        match method, url.path:
            case "POST", "/addinvoice":
                return hub.add_invoice(account, body)
            case "POST", "/payinvoice":
                return hub.pay(account, body)
            case "GET", "/decodeinvoice":
                return hub.decode(query.get("invoice", [""])[0])[1]
            case "GET", "/getinfo":
                return hub.lnd.call("GET", "/v1/getinfo")
            # There are no on-chain deposits.
            case "GET", "/getbtc" | "/getpending":
                return []
        hub.refresh(account)
        match method, url.path:
            case "GET", "/balance":
                return {"BTC": {"AvailableBalance": hub.balance(account)}}
            case "GET", "/gettxs":
                return hub.sent(account, query)
            case "GET", "/getuserinvoices":
                return hub.received(account, query)
            case "GET", path if path.startswith("/checkpayment/"):
                return hub.is_paid(account, path.removeprefix("/checkpayment/"))
        raise HubError("Not found", 8, 404)


class AdminHandler(Handler):
    def route(self, method, url, body):
        hub = self.server.hub
        match method, url.path:
            case "GET", "/accounts":
                return hub.accounts()
            case "POST", "/accounts":
                return hub.create(text(body.get("label", "")).strip())
            case "POST", "/fund":
                hub.fund(text(body.get("login")), whole(body.get("sats")))
                return {}
        raise HubError("Not found", 8, 404)

    def reply(self, status, answer):
        # The program that asks only shows the answer if the status is good.
        super().reply(200, answer)


class Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 128

    def __init__(self, address, handler, hub):
        super().__init__(address, handler)
        self.hub = hub

    def handle_error(self, *_):
        """Nothing: somebody hung up."""


def become_nobody(folder):
    """Gives up root, and with it everything in the node's data but the hub's own folder."""
    os.umask(0o077)
    os.makedirs(folder, exist_ok=True)
    for path in [folder, *(entry.path for entry in os.scandir(folder))]:
        os.chown(path, NOBODY, NOBODY, follow_symlinks=False)
    os.setgroups([])
    os.setgid(NOBODY)
    os.setuid(NOBODY)


def main():
    # As the first process of a container, it would ignore the signal otherwise. Stopping at any
    # moment is fine, because the database is always complete.
    signal.signal(signal.SIGTERM, lambda *_: os._exit(0))
    with open("/node/tls.cert") as file:
        lnd = Lnd(file.read())
    with open("/node/data/chain/bitcoin/regtest/admin.macaroon", "rb") as file:
        lnd.macaroon = file.read().hex()
    lnd.restrict()
    become_nobody(DATA)
    hub = Hub(lnd, f"{DATA}/hub.sqlite")
    admin = Server(("127.0.0.1", ADMIN_PORT), AdminHandler, hub)
    threading.Thread(target=admin.serve_forever, daemon=True).start()
    Server(("0.0.0.0", PORT), WalletHandler, hub).serve_forever()


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        sys.exit(f"Error: {error}")
