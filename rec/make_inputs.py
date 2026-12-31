"""Writes the requests of parity/run.py as inputs for rust-anything. usage: make_inputs.py RUN.py OUT.jsonl"""
import json, re, sys, urllib.parse
src = open(sys.argv[1]).read(); out = []; n = [0]
def new(): n[0] += 1; return f"v{n[0]}"
def add(name, m, path, body=None, **h):
    r = {"name": f"{len(out):03d}-" + re.sub("[^a-z0-9]+", "-", name.lower()).strip("-")[:50], "method": m, "path": path, "headers": {k.replace("_", "-"): v for k, v in h.items()}}
    if body is not None: r["body"] = body
    out.append(r)
def step(name, m, path, data=None, pair=None, csrf=True, headers=None, ref=None):
    h = {"X-Visitor": pair or new(), "Referer": "SITE" + (ref or "/"), **(headers or {})}; body = None
    if m not in ("GET", "HEAD"):
        body = urllib.parse.urlencode(data or {}); h["Content-Type"] = "application/x-www-form-urlencoded"
        if not csrf: h["X-Token"] = "none"
    if name == "remembered after session loss": h["X-Lose-Session"] = "1"
    add(name, m, path, body, **h)
    if m not in ("GET", "HEAD") or path in ("/login", "/chirps/1/edit", "/chirps/3/edit"):
        add(name + " follow", "GET", "/__follow", None, **{"X-Visitor": h["X-Visitor"]}); add(name + " db", "GET", "/__db")
body = src[src.index("g=new()"):src.index("import collections")]
body = re.sub(r"for s in r:\n( .*\n)+", "", body)
exec(body)
f = {"Content-Type": "application/x-www-form-urlencoded"}
add("json token", "POST", "/chirps", '{"message":"from json"}', **{"X-Visitor": "nobody", "Content-Type": "application/json", "Accept": "application/json", "X-Token": "none"})
for p in ("/favicon.svg", "/images/og.jpeg", "/build/manifest.json", "/nope.css", "/chirps/1", "/login/", "//login", "/?page=2", "/index.php", "/up", "/.env", "/../.env", "/storage/x"): add("get " + p, "GET", p, None, **{"X-Visitor": "walker"})
for p in ("/", "/login", "/chirps/1"): add("options " + p, "OPTIONS", p, None, **{"X-Visitor": "walker"})
add("ages", "POST", "/__ages", ""); add("ages guest", "GET", "/", None, **{"X-Visitor": "walker"})
add("ages login", "POST", "/login", "email=ann%40example.com&password=password1", **{"X-Visitor": "ages", **f}); add("ages owner", "GET", "/", None, **{"X-Visitor": "ages"})
open(sys.argv[2], "w").write("".join(json.dumps(r) + "\n" for r in out)); print(len(out), "requests")
