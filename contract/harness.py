"""Black-box harness for the API contract: starts a Hörwerk server (any implementation) and talks HTTP to it.

Nothing here imports the application. The server is started as a process with the same environment the
Docker image uses; the tests only see HTTP answers and the folders (inbox, library, config).

    HW_SERVER_CMD   command that starts the server (default: rust/target/release/hoerwerk – cargo build --release)
    HW_URL          use an already running server instead (folders: HW_ROOT)
"""
from __future__ import annotations

import http.client
import json
import os
import re
import shlex
import shutil
import signal
import socket
import subprocess
import tempfile
import time
import urllib.parse
from typing import Optional

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ADMIN = {"name": "admin", "password": "Vertrag-Admin-Kaffee-7"}
OWN = {"X-Requested-With": "Hoerwerk"}
# The tests stand on their own: whatever would go out to a real shop ends at once at a closed port, instead of depending on
# how quickly Audible answers today. Only the live tests (HW_LIVE=1) ask the real ones; stand-ins on this machine always work.
OFFLINE = {} if os.environ.get("HW_LIVE") else {
    **{k: "http://127.0.0.1:9" for k in ("HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy")},
    "NO_PROXY": "127.0.0.1,localhost", "no_proxy": "127.0.0.1,localhost"}


# inbox folder -> its server: deliver() uses it to press "scan now" (the scanner itself never looks sooner than every 10 s)
_SERVERS: dict = {}


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    """One server with throwaway folders. ``env`` adds/overrides variables (e.g. a prepared CONFIG_DIR)."""

    def __init__(self, env: Optional[dict] = None, config_dir: Optional[str] = None) -> None:
        self.dir = tempfile.mkdtemp(prefix="hw-contract-")
        self.config = config_dir or os.path.join(self.dir, "config")
        self.inbox = os.path.join(self.dir, "inbox")
        self.library = os.path.join(self.dir, "library")
        for d in (self.config, self.inbox, self.library):
            os.makedirs(d, exist_ok=True)
        self.port = free_port()
        self.env = {
            **os.environ, "PORT": str(self.port), "CONFIG_DIR": self.config, "INBOX_DIR": self.inbox,
            "LIBRARY_DIR": self.library, "AUTH_USER": ADMIN["name"], "AUTH_PASS": ADMIN["password"],
            # offline and deterministic: books are filed with their own tags, no shop lookups
            "MATCH_MODE": "off", "METADATA_FALLBACK": "false", "LIBRARY_AUTOFIX": "false", "SETTLE_SECONDS": "0", "SCAN_INTERVAL": "1",
            "DUPLICATES": "ask", "APP_LANGUAGE": "de", "MEDIA_SCAN_DELAY_SECONDS": "1", **OFFLINE, **(env or {}),
        }
        self.proc: Optional[subprocess.Popen] = None
        self.log = os.path.join(self.dir, "server.log")
        _SERVERS[self.inbox] = self

    def start(self) -> "Server":
        cmd = shlex.split(os.environ.get("HW_SERVER_CMD") or shlex.quote(os.path.join(ROOT, "rust", "target", "release", "hoerwerk")))
        self._out = open(self.log, "w")
        self.proc = subprocess.Popen(cmd, cwd=ROOT, env=self.env, stdout=self._out, stderr=subprocess.STDOUT)
        for _ in range(300):
            if self.proc.poll() is not None:
                raise RuntimeError("server ended:\n" + self.output())
            try:
                if self.request("GET", "/api/health")[0] == 200:
                    return self
            except OSError:
                pass
            time.sleep(0.1)
        raise RuntimeError("server did not start:\n" + self.output())

    def output(self) -> str:
        try:
            with open(self.log, encoding="utf-8", errors="replace") as fh:
                return fh.read()[-4000:]
        except OSError:
            return ""

    def stop(self, sig: int = signal.SIGTERM, timeout: float = 10) -> int:
        if self.proc and self.proc.poll() is None:
            self.proc.send_signal(sig)
            try:
                self.proc.wait(timeout)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
        if getattr(self, "_out", None):
            self._out.close()
        return self.proc.returncode if self.proc else 0

    def scan_now(self) -> None:
        """The "scan now" button: the inbox is looked at at once instead of at the next round."""
        try:
            status, headers, _ = self.request("POST", "/api/auth/login", {"name": ADMIN["name"], "password": ADMIN["password"]},
                                              headers=OWN)
            if status == 200:
                self.request("POST", "/api/audiobooks/scan", {}, headers=OWN, cookie=headers["set-cookie"].split(";")[0])
        except OSError:
            pass

    def cleanup(self) -> None:
        _SERVERS.pop(self.inbox, None)
        self.stop()
        shutil.rmtree(self.dir, ignore_errors=True)

    # -- HTTP ------------------------------------------------------------------
    def request(self, method: str, path: str, body=None, headers: Optional[dict] = None, cookie: str = "",
                raw: Optional[bytes] = None, host: Optional[str] = None):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=30)
        data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
        h = {"Host": host if host is not None else f"127.0.0.1:{self.port}"}
        if body is not None:
            h["Content-Type"] = "application/json"
        if cookie:
            h["Cookie"] = cookie
        h.update(headers or {})
        c.request(method, path, body=data, headers=h)
        r = c.getresponse()
        out = (r.status, {k.lower(): v for k, v in r.getheaders()}, r.read())
        c.close()
        return out


class Client:
    """A signed-in browser: keeps its session cookie, sends the page's own header with every change."""

    def __init__(self, server: Server, name: str = "", password: str = "") -> None:
        self.s = server
        self.cookie = ""
        if name:
            self.login(name, password)

    def login(self, name: str, password: str) -> dict:
        status, headers, body = self.s.request("POST", "/api/auth/login", {"name": name, "password": password},
                                               headers=OWN)
        if status != 200:
            raise AssertionError(f"login {name}: {status} {body[:200]!r}")
        self.cookie = headers["set-cookie"].split(";")[0]
        return json.loads(body)

    def call(self, method: str, path: str, body=None, expect: Optional[int] = 200, **kw):
        headers = {**OWN, **kw.pop("headers", {})} if method != "GET" else kw.pop("headers", {})
        status, hdrs, raw = self.s.request(method, path, body, headers=headers, cookie=self.cookie, **kw)
        data = json.loads(raw) if raw and hdrs.get("content-type", "").startswith("application/json") else raw
        if expect is not None and status != expect:
            raise AssertionError(f"{method} {path}: {status} (expected {expect}) {raw[:300]!r}")
        return data if expect is not None else (status, data)

    def get(self, path: str, **kw):
        return self.call("GET", path, **kw)

    def wait(self, check, seconds: float = 60, step: float = 0.3, what: str = ""):
        end = time.time() + seconds
        last = None
        while time.time() < end:
            last = check()
            if last:
                return last
            time.sleep(step)
        raise AssertionError(f"timed out waiting for {what or check}: last={last!r}")


def tone(path: str, seconds: float = 1.5, tags: Optional[dict] = None) -> None:
    """A short MP3 with tags (system ffmpeg)."""
    os.makedirs(os.path.dirname(path), exist_ok=True)
    meta = [x for k, v in (tags or {}).items() for x in ("-metadata", f"{k}={v}")]
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", f"sine=f=440:d={seconds}",
                    "-ar", "44100", "-ac", "2", *meta, path], check=True)


def deliver(inbox: str, name: str, files: dict) -> str:
    """A finished download: built beside the inbox, then moved in with one rename (like SABnzbd)."""
    tmp = os.path.join(os.path.dirname(inbox), ".incoming", name)
    for file, tags in files.items():
        tone(os.path.join(tmp, file), tags=tags)
    dest = os.path.join(inbox, name)
    os.makedirs(os.path.dirname(dest), exist_ok=True)
    os.rename(tmp, dest)
    if inbox in _SERVERS:
        _SERVERS[inbox].scan_now()
    return dest


class FakeUsenet:
    """A Newznab indexer and a SABnzbd in one tiny local server (both answer under /api)."""

    def __init__(self, releases: list, strict: bool = False) -> None:
        """``strict``: like a real indexer, a search only finds names that carry every word of it as it is spelled."""
        import http.server
        import threading
        self.releases, self.calls, self.added, self.strict = releases, [], [], strict
        self.prowlarr = [{"id": 1, "name": "Hörbuch-Index", "protocol": "usenet", "enable": True},
                         {"id": 2, "name": "Ein Torrent", "protocol": "torrent", "enable": True},
                         {"id": 3, "name": "Aus", "protocol": "usenet", "enable": False}]
        fake = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_GET(self):
                q = {k: v[0] for k, v in urllib.parse.parse_qs(urllib.parse.urlparse(self.path).query).items()}
                if urllib.parse.urlparse(self.path).path == "/api/v1/indexer":      # Prowlarr's list of indexers
                    ok = q.get("apikey") == "prowlarrkey12345"
                    body = json.dumps(fake.prowlarr if ok else {"message": "Unauthorized"}).encode()
                    self.send_response(200 if ok else 401)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                    return
                fake.calls.append(q)
                body, ctype = fake.answer(q)
                self.send_response(200)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):                     # SABnzbd's addfile: the NZB as a multipart form
                q = {k: v[0] for k, v in urllib.parse.parse_qs(urllib.parse.urlparse(self.path).query).items()}
                data = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                fake.calls.append(q)
                if q.get("mode") == "addfile" and b'name="name"' in data and self.headers.get("Content-Type", "").startswith("multipart/form-data"):
                    fake.added.append({**q, "file": data.decode("utf-8", "replace")})
                    out = {"status": True, "nzo_ids": [f"SABnzbd_nzo_{len(fake.added)}"]}
                else:
                    out = {"status": False, "error": "unknown mode"}
                body = json.dumps(out).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def finds(self, query: str, title: str) -> bool:
        def words(text: str) -> list:
            return re.findall(r"\w+", text.lower().replace("_", " "))
        return not self.strict or set(words(query)) <= set(words(title))

    def searches(self) -> list:
        """What the indexer was asked for, in order."""
        return [c.get("q", "") for c in self.calls if c.get("t") == "search"]

    def answer(self, q: dict):
        if q.get("t") == "caps":
            return (b'<caps><server title="Fake-Indexer"/><categories><category id="3000" name="Audio">'
                    b'<subcat id="3030" name="Audiobook"/></category></categories></caps>'), "application/xml"
        if q.get("t") == "search":
            items = "".join(
                f'<item><title>{r["title"]}</title><link>{self.url}/getnzb/{i}?r=secretkey123</link>'
                f'<newznab:attr name="size" value="{r["size"]}"/><newznab:attr name="category" value="3030"/></item>'
                for i, r in enumerate(self.releases) if self.finds(q.get("q", ""), r["title"]))
            return (f'<rss xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>{items}'
                    f'</channel></rss>').encode(), "application/xml"
        mode = q.get("mode")
        if mode == "version":
            out = {"version": "4.5.0"}
        elif mode == "get_cats":
            out = {"categories": ["*", "hoerbuecher"]}
        elif mode == "addurl":
            self.added.append(q)
            out = {"status": True, "nzo_ids": [f"SABnzbd_nzo_{len(self.added)}"]}
        elif mode == "queue":
            out = {"queue": {"paused": False, "speed": "5.0 M", "kbpersec": "5120.00", "slots": [
                {"nzo_id": f"SABnzbd_nzo_{n + 1}", "filename": a["nzbname"], "status": "Downloading",
                 "percentage": "42", "mb": "500.00", "mbleft": "290.00", "timeleft": "0:12:30",
                 "cat": "hoerbuecher"} for n, a in enumerate(self.added)]}}
        elif mode == "history":
            out = {"history": {"slots": []}}
        else:
            out = {"status": False, "error": "unknown mode"}
        return json.dumps(out).encode(), "application/json"

    def close(self) -> None:
        self.server.shutdown()


class FakeMediaServers:
    """Audiobookshelf and Plex in one tiny local server: answers what Hörwerk asks and notes every call."""

    def __init__(self) -> None:
        import http.server
        import threading
        self.calls = []
        self.bodies = []                       # (method, path, JSON body – or the bytes) of every call that sent one
        self.extra_items = []                  # further library items a test puts in (id, relPath, path)
        self.plex_albums = []                  # Plex albums: {ratingKey, addedAt, tracks: [{ratingKey, addedAt, file}]}
        self.on_refresh = None                 # called when Hörwerk asks Plex to read the files
        self.broken = set()                    # paths that answer 500
        fake = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def answer(self):
                fake.calls.append((self.command, self.path, self.headers.get("Authorization"),
                                   self.headers.get("X-Plex-Token")))
                path = urllib.parse.urlparse(self.path).path
                out, status = {}, 200
                now_ms = int(time.time() * 1000)
                raw = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                try:
                    sent = json.loads(raw or b"{}")
                except ValueError:
                    sent = raw
                if sent:
                    fake.bodies.append((self.command, path, sent))
                query = urllib.parse.parse_qs(urllib.parse.urlparse(self.path).query)
                item = next((i for i in fake.extra_items if path.startswith(f"/api/items/{i['id']}")), None)
                if path in fake.broken:
                    status = 500
                elif item and path == f"/api/items/{item['id']}/cover":
                    # as Audiobookshelf: a cover must be a file it has read in; the same path again changes nothing
                    media = item.setdefault("media", {})
                    if self.command == "DELETE":
                        media["coverPath"] = None
                    elif sent.get("cover") not in [f["metadata"]["path"] for f in item.get("libraryFiles", [])]:
                        status, out = 500, "Invalid cover path"
                    else:
                        media["coverPath"] = sent["cover"]
                elif item and path == f"/api/items/{item['id']}" and self.command == "GET":
                    out = item
                elif path == "/login":
                    if sent == {"username": "eva", "password": "richtig"}:
                        out = {"user": {"id": "abs-eva", "username": "eva"}}
                    else:
                        status = 401
                elif path == "/api/users":
                    out = {"users": [{"id": "abs-eva", "username": "eva"}, {"id": "abs-max", "username": "max"}]}
                elif path == "/api/users/abs-eva":
                    out = {"mediaProgress": [
                        {"libraryItemId": "li1", "progress": 1, "isFinished": True, "finishedAt": now_ms, "lastUpdate": now_ms},
                        {"libraryItemId": "li2", "progress": 0.4, "isFinished": False, "lastUpdate": now_ms - 1000},
                        {"libraryItemId": "pod", "episodeId": "e1", "progress": 1}]}
                elif path == "/api/users/abs-eva/listening-stats":
                    out = {"days": {time.strftime("%Y-%m-%d"): 5400}}
                elif path.startswith("/api/libraries/lib-books/items"):
                    out = {"results": [{"id": "li1", "media": {"duration": 3600, "metadata": {"title": "Gehört", "authorName": "A", "asin": "b0heard001"}}},
                                       {"id": "li2", "media": {"duration": 7200, "metadata": {"title": "Halb", "authorName": "B"}}},
                                       *fake.extra_items]}
                elif path == "/api/libraries":
                    out = {"libraries": [{"id": "lib-books", "name": "Hörbücher", "mediaType": "book"},
                                         {"id": "lib-pods", "name": "Podcasts", "mediaType": "podcast"}]}
                elif path == "/library/sections/7/refresh":
                    if fake.on_refresh:
                        fake.on_refresh()
                elif path == "/library/sections/7/all" and self.command == "GET":
                    albums = sorted(fake.plex_albums, key=lambda a: -a["addedAt"])
                    if "title" in query:            # as Plex: a part of the title, any case
                        albums = [a for a in albums if query["title"][0].lower() in a.get("title", "").lower()]
                    out = {"MediaContainer": {"Metadata": [{"ratingKey": a["ratingKey"], "addedAt": a["addedAt"]}
                                                           for a in albums]}}
                elif path.startswith("/library/metadata/") and path.endswith("/posters") and self.command == "POST":
                    key = urllib.parse.unquote(path.split("/")[3])
                    album = next((a for a in fake.plex_albums if a["ratingKey"] == key), None)
                    if album is None:
                        status = 404
                    else:                           # as Plex: an uploaded picture is the one shown
                        album["thumb"] = raw
                elif path.startswith("/library/metadata/") and path.endswith("/children"):
                    key = urllib.parse.unquote(path.split("/")[3])
                    tracks = next((a["tracks"] for a in fake.plex_albums if a["ratingKey"] == key), [])
                    out = {"MediaContainer": {"Metadata": [
                        {"ratingKey": t["ratingKey"], "addedAt": t["addedAt"], "Media": [{"Part": [{"file": t["file"]}]}]}
                        for t in tracks]}}
                elif path == "/library/sections":
                    out = {"MediaContainer": {"Directory": [
                        {"key": "1", "title": "Filme", "type": "movie"},
                        {"key": "7", "title": "Hörbücher", "type": "artist", "Location": [{"path": "/audiobooks"}]}]}}
                body = json.dumps(out).encode() if not isinstance(out, str) else out.encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json" if not isinstance(out, str) else "text/plain")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = answer

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self) -> None:
        self.server.shutdown()


class FakeAnswer:
    """A local server that answers every request the same way: a status, a content type and a body (an HTML page, an error)."""

    def __init__(self, status: int = 200, ctype: str = "text/html", body: bytes = b"<html><body>Router-Anmeldung</body></html>") -> None:
        import http.server
        import threading
        self.calls = []
        fake = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def answer(self):
                fake.calls.append(self.path)
                self.rfile.read(int(self.headers.get("Content-Length") or 0))
                self.send_response(fake.status)
                self.send_header("Content-Type", fake.ctype)
                self.send_header("Content-Length", str(len(fake.body)))
                self.end_headers()
                self.wfile.write(fake.body)

            do_GET = do_POST = do_PUT = do_DELETE = answer

        self.status, self.ctype, self.body = status, ctype, body
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self) -> None:
        self.server.shutdown()


class FakeTelegram:
    """The part of Telegram's Bot API that Hörwerk uses, with the answers the real one gives (looked up there)."""

    TOKEN = "123456:nur-ein-token-fuer-den-test"
    BLOCKED = 666                              # a person who blocked the bot
    MOVED = -400                               # a group that became a supergroup

    def __init__(self) -> None:
        import http.server
        import threading
        self.calls = []                        # (method of the API, JSON body)
        self.updates = []                      # what getUpdates answers
        self.busy = 0                          # so many messages are refused with "too many requests" first
        self.webhook = False                   # another program receives the bot's messages
        self.page = False                      # something in between answers with a web page
        fake = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
                token, _, method = self.path.removeprefix("/bot").partition("/")
                fake.calls.append((method, body))
                status, out = fake.answer(method, body) if token == fake.TOKEN else fake.refuse(401, "Unauthorized")
                data = b"<html>Anmeldung im Hotel-WLAN</html>" if fake.page else json.dumps(out).encode()
                self.send_response(200 if fake.page else status)
                self.send_header("Content-Type", "text/html" if fake.page else "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    @staticmethod
    def refuse(status: int, description: str, **parameters):
        out = {"ok": False, "error_code": status, "description": description}
        return status, {**out, "parameters": parameters} if parameters else out

    def answer(self, method: str, body: dict):
        if method == "getMe":
            return 200, {"ok": True, "result": {"id": 123456, "is_bot": True, "first_name": "Hörwerk", "username": "hoerwerk_test_bot"}}
        if method == "getUpdates":
            if self.webhook:
                return self.refuse(409, "Conflict: can't use getUpdates method while webhook is active; use deleteWebhook to delete the webhook first")
            return 200, {"ok": True, "result": self.updates}
        if method != "sendMessage":
            return self.refuse(404, "Not Found")
        if self.busy:
            self.busy -= 1
            return self.refuse(429, "Too Many Requests: retry after 1", retry_after=1)
        if body["chat_id"] == self.BLOCKED:
            return self.refuse(403, "Forbidden: bot was blocked by the user")
        if body["chat_id"] == self.MOVED:
            return self.refuse(400, "Bad Request: group chat was upgraded to a supergroup chat", migrate_to_chat_id=-1001234)
        if body["chat_id"] == 1:
            return self.refuse(400, "Bad Request: chat not found")
        return 200, {"ok": True, "result": {"message_id": 1, "chat": {"id": body["chat_id"]}, "text": body["text"]}}

    def sent(self) -> list:
        """The messages that were delivered or refused, oldest first."""
        return [body for method, body in self.calls if method == "sendMessage"]

    def close(self) -> None:
        self.server.shutdown()


def quote(path: str) -> str:
    return urllib.parse.quote(path, safe="")


# -- Ed25519 (RFC 8032, section 6 – the reference code): the fake sign-in provider signs its ID tokens with it ----
_P = 2 ** 255 - 19
_Q = 2 ** 252 + 27742317777372353535851937790883648493
_D = -121665 * pow(121666, _P - 2, _P) % _P
_SQRT_M1 = pow(2, (_P - 1) // 4, _P)


def _inv(x: int) -> int:
    return pow(x, _P - 2, _P)


def _add(a, b):
    x1, x2 = (a[1] - a[0]) * (b[1] - b[0]) % _P, (a[1] + a[0]) * (b[1] + b[0]) % _P
    c, d = 2 * a[3] * b[3] * _D % _P, 2 * a[2] * b[2] % _P
    e, f, g, h = x2 - x1, d - c, d + c, x2 + x1
    return (e * f, g * h, f * g, e * h)


def _mul(s: int, point):
    out = (0, 1, 1, 0)
    while s > 0:
        if s & 1:
            out = _add(out, point)
        point = _add(point, point)
        s >>= 1
    return out


def _recover_x(y: int, sign: int) -> int:
    x2 = (y * y - 1) * _inv(_D * y * y + 1)
    x = pow(x2, (_P + 3) // 8, _P)
    if (x * x - x2) % _P:
        x = x * _SQRT_M1 % _P
    return _P - x if (x & 1) != sign else x


_GY = 4 * _inv(5) % _P
_GX = _recover_x(_GY, 0)
_G = (_GX, _GY, 1, _GX * _GY % _P)


def _compress(point) -> bytes:
    zi = _inv(point[2])
    x, y = point[0] * zi % _P, point[1] * zi % _P
    return int.to_bytes(y | ((x & 1) << 255), 32, "little")


def _expand(secret: bytes):
    import hashlib
    h = hashlib.sha512(secret).digest()
    a = int.from_bytes(h[:32], "little")
    a &= (1 << 254) - 8
    a |= 1 << 254
    return a, h[32:]


def ed25519_public(secret: bytes) -> bytes:
    return _compress(_mul(_expand(secret)[0], _G))


def ed25519_sign(secret: bytes, msg: bytes) -> bytes:
    import hashlib
    a, prefix = _expand(secret)
    pub = _compress(_mul(a, _G))
    r = int.from_bytes(hashlib.sha512(prefix + msg).digest(), "little") % _Q
    big_r = _compress(_mul(r, _G))
    h = int.from_bytes(hashlib.sha512(big_r + pub + msg).digest(), "little") % _Q
    return big_r + int.to_bytes((r + h * a) % _Q, 32, "little")


def b64url(data: bytes) -> str:
    import base64
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


class FakeIdP:
    """A sign-in provider (OpenID Connect) on this machine – http is allowed for 127.0.0.1 only.

    Like Authelia: discovery, keys, token endpoint (checks client secret and PKCE), userinfo (name and groups only
    there). ``authorize`` stands for the person signing in at the provider: it hands out a code for the request the
    browser was sent with. ``forge`` makes the next ID token go wrong on purpose (another key, nonce, audience)."""

    def __init__(self, client_id: str = "hoerwerk", secret: str = "geheim-1234") -> None:
        import hashlib
        import http.server
        import threading
        self.client_id, self.secret = client_id, secret
        self.key = hashlib.sha256(b"fake idp key").digest()
        self.codes: dict = {}
        self.tokens: dict = {}
        self.forge = ""
        self.token_calls = []
        fake = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def send(self, status: int, out: dict):
                body = json.dumps(out).encode() if not isinstance(out, str) else out.encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json" if not isinstance(out, str) else "text/plain")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                path = urllib.parse.urlparse(self.path).path
                if path == "/.well-known/openid-configuration":
                    u = fake.url
                    self.send(200, {"issuer": fake.issuer, "authorization_endpoint": u + "/authorize",
                                    "token_endpoint": u + "/token", "userinfo_endpoint": u + "/userinfo",
                                    "jwks_uri": u + "/jwks", "response_types_supported": ["code"],
                                    "code_challenge_methods_supported": ["S256"],
                                    "id_token_signing_alg_values_supported": ["EdDSA"],
                                    "authorization_response_iss_parameter_supported": True})
                elif path == "/jwks":
                    self.send(200, {"keys": [{"kty": "OKP", "crv": "Ed25519", "kid": "k1", "use": "sig",
                                              "x": b64url(ed25519_public(fake.key))}]})
                elif path == "/userinfo":
                    claims = fake.tokens.get(self.headers.get("Authorization", "").removeprefix("Bearer "))
                    self.send(200, claims["info"]) if claims else self.send(401, {"error": "invalid_token"})
                else:
                    self.send(404, {})

            def do_POST(self):
                import base64
                form = dict(urllib.parse.parse_qsl(self.rfile.read(int(self.headers.get("Content-Length") or 0)).decode()))
                fake.token_calls.append(form)
                auth = self.headers.get("Authorization", "")
                if auth != "Basic " + base64.b64encode(f"{fake.client_id}:{fake.secret}".encode()).decode():
                    return self.send(401, {"error": "invalid_client"})
                grant = fake.codes.pop(form.get("code", ""), None)
                if not grant or form.get("redirect_uri") != grant["redirect_uri"]:
                    return self.send(400, {"error": "invalid_grant"})
                verifier = form.get("code_verifier", "")
                if b64url(hashlib.sha256(verifier.encode()).digest()) != grant["challenge"]:
                    return self.send(400, {"error": "invalid_grant", "error_description": "PKCE"})
                now = int(time.time())
                claims = {"iss": fake.issuer, "aud": fake.client_id, "sub": grant["sub"], "exp": now + 300, "iat": now,
                          "nonce": grant["nonce"], "amr": grant["amr"]}
                key = fake.key
                if fake.forge == "key":
                    key = hashlib.sha256(b"someone else").digest()
                elif fake.forge == "nonce":
                    claims["nonce"] = "replayed"
                elif fake.forge == "aud":
                    claims["aud"] = "another-app"
                elif fake.forge == "expired":
                    claims["exp"] = now - 3600
                head = b64url(json.dumps({"alg": "EdDSA", "kid": "k1", "typ": "JWT"}).encode())
                body = b64url(json.dumps(claims).encode())
                sig = b64url(ed25519_sign(key, f"{head}.{body}".encode()))
                access = b64url(os.urandom(24))
                fake.tokens[access] = {"info": {"sub": grant["sub"], **grant["info"]}}
                self.send(200, {"access_token": access, "token_type": "Bearer", "expires_in": 300,
                                "id_token": f"{head}.{body}.{sig}"})

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        self.issuer = self.url
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def authorize(self, location: str, sub: str, info: Optional[dict] = None, amr=("pwd",)) -> str:
        """The person signs in at the provider: the address the provider sends the browser back to."""
        q = dict(urllib.parse.parse_qsl(urllib.parse.urlparse(location).query))
        assert q["response_type"] == "code" and q["code_challenge_method"] == "S256", q
        assert q["client_id"] == self.client_id and "openid" in q["scope"].split(), q
        code = b64url(os.urandom(16))
        self.codes[code] = {"sub": sub, "nonce": q["nonce"], "challenge": q["code_challenge"],
                            "redirect_uri": q["redirect_uri"], "info": info or {}, "amr": list(amr)}
        back = urllib.parse.urlparse(q["redirect_uri"])
        query = urllib.parse.urlencode({"code": code, "state": q["state"], "iss": self.issuer})
        return f"{back.path}?{query}"

    def close(self) -> None:
        self.server.shutdown()
