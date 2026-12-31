"""Makes a server repeatable, so that rust-anything can record and replay it.

usage: adapter.py PORT EMPTY_DATABASE COMMAND...   (@PORT in COMMAND is the port it must use)

It starts COMMAND on a new copy of the database, and answers on PORT. Requests have test headers:
  X-Visitor: a name; each visitor has its own cookies
  X-Token: none = do not add the CSRF token to a form; header = send it as X-CSRF-TOKEN
  X-No-Referer: 1 = send no Referer
  X-Lose-Session: 1 = forget the session cookie first
Random values (tokens, cookie values, the port) become fixed words. Paths of the test only:
  GET /__follow   the page that the last redirect of the visitor points to
  GET /__db       the users and chirps
  POST /__ages    chirps with many ages, and edited ones
"""
import datetime, http.server, os, re, shutil, sqlite3, subprocess, sys, tempfile, time, threading
import requests
PORT, EMPTY, CMD = int(sys.argv[1]), sys.argv[2], sys.argv[3:]
import socket
s = socket.socket(); s.bind(("127.0.0.1", 0)); BACK = s.getsockname()[1]; s.close()
DIR = tempfile.mkdtemp(prefix="rec-"); DB = DIR + "/database.sqlite"; shutil.copy(EMPTY, DB)
BASE = f"http://127.0.0.1:{BACK}"
AGES = [40, 90, 119, 121, 1800, 3590, 3610, 5400, 7190, 7210, 40000, 86000, 86500, 130000, 172700, 172900, 5*86400+9, 6.6*86400, 7*86400+60, 10*86400, 13.5*86400, 14*86400+60, 20*86400, 45*86400, 100*86400, 200*86400, 500*86400, 3000*86400]
child = subprocess.Popen([a.replace("@PORT", str(BACK)) for a in CMD],
    env={**os.environ, "DB_DATABASE": DB, "DATABASE_PATH": DB, "BIND_ADDR": f"127.0.0.1:{BACK}", "BCRYPT_ROUNDS": "4"}, stdout=open(DIR+"/log", "w"), stderr=subprocess.STDOUT)
for _ in range(200):
    try: requests.get(BASE + "/robots.txt", timeout=2); break
    except requests.RequestException: time.sleep(0.05)
jars, last = {}, {}
def db(): c = sqlite3.connect(DB, timeout=10); return c
def spread():
    # Each chirp gets its own time, so the order and the "x ago" texts do not depend on the clock.
    if AGED[0]: return
    c = db(); c.execute("update chirps set created_at=datetime(strftime('%s','now')-5400+id,'unixepoch'), updated_at=datetime(strftime('%s','now')-5400+id,'unixepoch')"); c.commit(); c.close()
AGED = [False]
def ages():
    AGED[0] = True; c = db(); c.execute("delete from chirps"); now = datetime.datetime.now(datetime.timezone.utc)
    f = lambda a: (now - datetime.timedelta(seconds=a)).strftime("%Y-%m-%d %H:%M:%S")
    for i, a in enumerate(AGES): c.execute("insert into chirps(user_id,message,created_at,updated_at) values(1,?,?,?)", (f"age {i}", f(a), f(a - (0, 4, 5, 6, 30)[i % 5])))
    c.commit(); c.close(); return b"done"
def dump():
    c = db(); out = [repr(r) for r in c.execute("select id,name,email,email_verified_at,substr(password,1,7),length(password),length(remember_token) from users order by id")]
    out += [repr(r) for r in c.execute("select id,user_id,message,length(created_at),length(updated_at) from chirps order by id")]
    out += [repr(r) for r in c.execute("select distinct user_id is null, typeof(last_activity) from sessions order by 1")]
    c.close(); return "\n".join(out).encode()
def clean(b):
    b = b.replace(BASE.encode(), b"http://site"); b = re.sub(rb'(name="_token" value=")[^"]+"', rb'\1TOKEN"', b)
    return b
lock = threading.Lock()
class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(s, *a): pass
    def answer(s, status, headers, body):
        s.send_response_only(status)
        for k, v in headers: s.send_header(k, v)
        s.send_header("Content-Length", str(len(body))); s.end_headers()
        if s.command != "HEAD": s.wfile.write(body)
    def go(s):
        with lock: s.run()
    def run(s):
        body = s.rfile.read(int(s.headers.get("Content-Length") or 0))
        if s.path == "/__db": return s.answer(200, [("Content-Type", "text/plain")], dump())
        if s.path == "/__ages": return s.answer(200, [("Content-Type", "text/plain")], ages())
        spread(); who = s.headers.get("X-Visitor", "nobody"); jar = jars.setdefault(who, requests.Session()); path = s.path
        if path == "/__follow": path = last.get(who, "/")
        if s.headers.get("X-Lose-Session"):
            for c in list(jar.cookies):
                if "session" in c.name: jar.cookies.clear(c.domain, c.path, c.name)
        h = {k: v.replace("SITE", BASE) for k, v in s.headers.items() if k.lower() not in ("host", "content-length", "connection") and not k.startswith(("X-Visitor", "X-Token", "X-Lose"))}
        h.pop("X-No-Referer", None) or h.setdefault("Referer", BASE + "/")
        if s.command not in ("GET", "HEAD") and s.headers.get("X-Token") != "none":
            m = None
            for page in ("/login", "/"):
                m = m or re.search(r'name="_token" value="([^"]+)"', jar.get(BASE + page, allow_redirects=False).text)
            if s.headers.get("X-Token") == "header": h["X-CSRF-TOKEN"] = m[1]
            else: body = b"_token=" + m[1].encode() + (b"&" + body if body else b"")
        r = requests.Request(s.command, BASE + "/", headers=h, data=body or None); p = jar.prepare_request(r); p.url = BASE + path
        r = jar.send(p, allow_redirects=False)
        if "location" in r.headers: last[who] = r.headers["location"].replace(BASE, "") or "/"
        out = []
        for k, v in r.raw.headers.items():
            k = k.lower()
            if k in ("connection", "content-length", "transfer-encoding", "host", "date", "x-powered-by", "keep-alive"): continue
            if k == "set-cookie":
                name, rest = v.split("=", 1); value, _, attrs = rest.partition(";"); a = sorted(re.sub(r"expires=.*", "expires", x.strip()) for x in attrs.split(";"))
                age = [int(x[8:]) for x in a if x.lower().startswith("max-age=")]
                out.append(("X-Cookie-" + re.sub("[^A-Za-z]", "", name)[:20], ("deleted " if age and age[0] <= 0 else "set ") + "; ".join(a))); continue
            out.append((k, v.replace(BASE, "http://site")))
        s.answer(r.status_code, out, clean(r.content))
    do_GET = do_HEAD = do_POST = do_PUT = do_PATCH = do_DELETE = do_OPTIONS = go
import signal, atexit
def end(*a): child.terminate(); shutil.rmtree(DIR, ignore_errors=True); os._exit(0)
signal.signal(signal.SIGTERM, end); signal.signal(signal.SIGINT, end)
http.server.ThreadingHTTPServer(("127.0.0.1", PORT), H).serve_forever()
