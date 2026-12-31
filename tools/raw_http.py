"""Sends strange HTTP to the server, byte by byte. usage: raw_http.py PORT"""
import socket, sys, threading, time
PORT = int(sys.argv[1]); bad = 0
def talk(data, wait=3.0, shut=False):
    s = socket.create_connection(("127.0.0.1", PORT)); s.settimeout(wait); s.sendall(data)
    if shut: s.shutdown(socket.SHUT_WR)
    out = b""
    try:
        while part := s.recv(65536): out += part
    except TimeoutError: out += b"<open>"
    except ConnectionResetError: out += b"<reset>"
    s.close(); return out
def check(name, data, want, **k):
    global bad
    got = [l.split()[1].decode() for l in talk(data, **k).replace(b"HTTP/1.1 ", b"\0HTTP/1.1 ").split(b"\0") if l.startswith(b"HTTP/1.1")]
    ok = got == want; bad += not ok; print("ok " if ok else "BAD", name, got)
H = b"Host: x\r\n"; C = b"Connection: close\r\n"; R = b"GET /robots.txt HTTP/1.1\r\n" + H
check("close", R + C + b"\r\n", ["200"])
check("two at once", R + b"\r\n" + R + C + b"\r\n", ["200", "200"])
check("http 1.0", b"GET /robots.txt HTTP/1.0\r\n\r\n", ["200"])
check("chunked", b"POST /nope HTTP/1.1\r\n" + H + b"Transfer-Encoding: chunked\r\n\r\n3;a=b\r\nabc\r\n1\r\nd\r\n0\r\nX: y\r\n\r\n" + R + C + b"\r\n", ["404", "200"])
check("bad chunk", b"POST /nope HTTP/1.1\r\n" + H + b"Transfer-Encoding: chunked\r\n\r\n+3\r\nabc\r\n0\r\n\r\n", ["400"])
check("length and chunked", b"POST / HTTP/1.1\r\n" + H + b"Content-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n", ["400"])
check("two lengths", b"POST / HTTP/1.1\r\n" + H + b"Content-Length: 3\r\nContent-Length: 4\r\n\r\nabcd", ["400"])
check("wrong length", b"POST / HTTP/1.1\r\n" + H + b"Content-Length: +3\r\n\r\nabc", ["400"])
check("space before colon", b"GET / HTTP/1.1\r\nHost : x\r\n\r\n", ["400"])
check("folded header", R + b"A: b\r\n c\r\n\r\n", ["400"])
check("line feed only", b"GET / HTTP/1.1\nHost: x\n\n", [], wait=1)
check("bad line in a value", R + b"A: b\nC: d\r\n\r\n", ["400"])
check("not http", b"hello\r\n\r\n", ["400"])
check("bad host", b"GET / HTTP/1.1\r\nHost: a/b\r\n" + C + b"\r\n", ["400"])
check("two hosts", R + H + b"\r\n", ["400"])
check("large head", R + b"A: " + b"x" * 70000 + b"\r\n\r\n", ["431"])
check("large body", b"POST / HTTP/1.1\r\n" + H + b"Content-Length: 9000000\r\n\r\nabc", ["413"], wait=3)
check("large chunk", b"POST / HTTP/1.1\r\n" + H + b"Transfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\n", ["413"], wait=3)
check("continue", b"POST /nope HTTP/1.1\r\n" + H + C + b"Expect: 100-continue\r\nContent-Length: 1\r\n\r\na", ["100", "404"])
check("body cut", b"POST / HTTP/1.1\r\n" + H + b"Content-Length: 9\r\n\r\nabc", [], shut=True)
for p in (b"/../Cargo.toml", b"/%2e%2e/Cargo.toml", b"/build/../../Cargo.toml", b"/..%2fCargo.toml", b"//etc/passwd", b"/robots.txt%00", b"/%ff"):
    check(p.decode(), b"GET " + p + b" HTTP/1.1\r\n" + H + C + b"\r\n", ["404"])
r = talk(b"GET /?a=%0d%0aX:1 HTTP/1.1\r\nHost: x\r\nReferer: http://e/\r\nCookie: laravel-session=a%0d%0ab; laravel-session\r\n" + C + b"\r\n"); bad += b"\r\nX:1" in r or b"200 OK" not in r
# Slow visitors: 200 that send almost nothing must not stop the others.
slow = [socket.create_connection(("127.0.0.1", PORT)) for _ in range(200)]
for s in slow: s.sendall(b"POST /login HTTP/1.1\r\nHost: x\r\nContent-Length: 100\r\n")
times = []
for _ in range(20): t = time.time(); talk(b"GET / HTTP/1.1\r\n" + H + C + b"\r\n"); times.append(time.time() - t)
print("with 200 slow visitors: slowest of 20 pages %.1f ms" % (max(times) * 1000)); bad += max(times) > 0.5
t = time.time(); slow[0].settimeout(30); end = slow[0].recv(10); print("the server ends a slow visitor after %.0f s" % (time.time() - t)); bad += end != b""
print("mistakes:", bad); sys.exit(bad > 0)
