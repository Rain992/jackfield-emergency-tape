#!/usr/bin/env python3
"""Attacks the player from another computer (the pretend studio network). Run: TEST=security_test tests/run_network.sh"""
import re, socket, sys, time, warnings
from common import *
bad = 0
def check(n, ok, i=""):
    global bad; bad |= not ok; print(("PASS " if ok else "FAIL ") + n, i, flush=True)
# Whether nothing answers on a port
def refused(port):
    try: socket.create_connection((IP, port), 2).close(); return False
    except OSError: return True
A = K()
s = ok("GET", "/settings"); s["stations"][0]["play"]["autoStart"] = True; two = json.loads(json.dumps(s["stations"][0])); two["id"] = 2; two["name"] = "Two"; s["stations"].append(two); ok("PUT", "/settings", s)
import io, math, struct, wave
b = io.BytesIO(); w = wave.open(b, "wb"); w.setnchannels(2); w.setsampwidth(2); w.setframerate(48000); w.writeframes(b"".join(struct.pack("<hh", *[int(8000 * math.sin(i / 20))] * 2) for i in range(96000))); w.close(); WAV = b.getvalue()
t1, t2 = upload(1, "one.wav", WAV), upload(2, "two.wav", WAV)
# What can be reached without a key: nothing. `every` is all of the API, and `own` the part about one station.
check("the unencrypted page is not on the network", refused(8105)); check("the simple port is closed until asked for", refused(8107))
every = [("GET", "/status"), ("GET", "/ws"), ("GET", "/events"), ("GET", "/settings"), ("PUT", "/settings"), ("GET", "/security"), ("POST", "/keys"), ("DELETE", "/keys/1"), ("POST", "/users"), ("DELETE", "/users/1"), ("POST", "/users/1/reset"), ("GET", "/devices"), ("GET", "/streams"), ("POST", "/stop"), ("POST", "/restart"), ("GET", "/certificate"), ("GET", "/stations"), ("GET", "/nothing")]
own = lambda i: [("GET", f"/stations/{i}/status"), ("GET", f"/stations/{i}/ws"), ("GET", f"/stations/{i}/ready"), ("POST", f"/stations/{i}/actions/stop"), ("GET", f"/stations/{i}/tapes"), ("PUT", f"/stations/{i}/playlist"), ("GET", f"/stations/{i}/playlist"), ("POST", f"/stations/{i}/uploads"), ("OPTIONS", f"/stations/{i}/uploads"), ("PATCH", f"/stations/{i}/uploads/x"), ("DELETE", f"/stations/{i}/tapes/{t2}"), ("GET", f"/stations/{i}/tapes/{t2}/sound"), ("GET", f"/stations/{i}/sdp")]
r = [(m, p, req(m, p)[0]) for m, p in every + own(1)]; check("without a key everything is refused", all(x[2] == 401 for x in r), [x for x in r if x[2] != 401] or f"{len(r)} addresses")
check("a key in the address does nothing", req("GET", "/status?key=" + KEY)[0] == 401)
op, man, op1 = make("Switcher", "operator"), make("Producer", "manager", [1]), make("Operator 1", "operator", [1]); O, M, O1 = K(op), K(man), K(op1)
# levels
check("an operator can press buttons", req("POST", "/stations/2/actions/start", **O)[0] == 200)
r = [(m, p, req(m, p, **O)[0]) for m, p in every if p not in ("/status", "/ws", "/events", "/stations")] + [(m, p, req(m, p, {} if m in ("PUT",) else None, **O)[0]) for m, p in [("PUT", "/stations/1/playlist"), ("POST", "/stations/1/uploads"), ("PATCH", "/stations/1/uploads/x"), ("DELETE", f"/stations/1/tapes/{t1}"), ("PUT", f"/stations/1/tapes/{t1}"), ("POST", f"/stations/1/tapes/{t1}/check"), ("GET", "/stations/1/sdp")]]
check("and nothing else", all(x[2] == 403 for x in r), [x for x in r if x[2] != 403] or f"{len(r)} tried")
r = [(m, p, req(m, p, **M)[0]) for m, p in every if p not in ("/status", "/ws", "/events", "/stations")]; check("a manager cannot reach settings or keys", all(x[2] == 403 for x in r), [x for x in r if x[2] != 403])
check("a manager can upload to their own station", create(1, "x.wav", 100, man)[0] == 201 and req("PUT", "/stations/1/playlist", {"items": [t1, t1]}, **M)[0] == 200)
r = [(m, p, req(m, p, **M)[0]) for m, p in own(2) + own(77)]; check("another station looks as if it does not exist", all(x[2] == 404 for x in r), [x for x in r if x[2] != 404])
r = [req("GET", p, **M)[0] for p in ("/stations/02/tapes", "/stations/%32/tapes", "/stations/1/../2/tapes", "/stations//2/tapes", "/stations/2%2f/tapes", "/stations/+2/tapes", "/stations/-1/tapes", "/api/v1/api/v1/stations/2/tapes", "/stations/1/api/v1/stations/2/tapes")]; check("and tricks with the number do not help", 200 not in r, r)
check("nor its tapes through their own station", req("GET", f"/stations/1/tapes/{t2}/sound", Range="bytes=0-9", **M)[0] == 404 and req("DELETE", f"/stations/1/tapes/{t2}", **M)[0] == 409 and req("PUT", "/stations/1/playlist", {"items": [t2]}, **M)[0] == 409)
u2 = create(2, "y.wav", 100)[2]["location"].split("/")[-1]; check("nor its uploads", patch(f"/api/v1/stations/1/uploads/{u2}", 0, b"x", man)[0] == 404)
check("status and log only show their own station", [x["id"] for x in json.loads(req("GET", "/status", **O1)[1])["stations"]] == [1] and not re.search("Two|Security|two", req("GET", "/events", **O1)[1]))
check("nothing ever shows a key", all(k not in req("GET", p, **A)[1] for k in (KEY, op, man) for p in ("/settings", "/security", "/events", "/status")))
# browsers and hostile sites
import base64, hashlib, hmac
# The code that an authenticator app would show, and one try at signing in
def totp(k, d=0):
    h = hmac.new(base64.b32decode(k), struct.pack(">Q", int(time.time()) // 30 + d), hashlib.sha1).digest(); o = h[19] & 15
    return f"{(struct.unpack('>I', h[o:o+4])[0] & 0x7fffffff) % 10**6:06}"
def enter(src="10.9.0.2", **b):
    if src == "10.9.0.2": req("GET", "/status", **A)  # a right key, so this test's own wrong tries do not add up
    return req("POST", "/sign-in", b, src=src)
check("nobody can make the first admin account from afar", req("POST", "/setup", {"username": "evil", "password": "purple tractor sings"})[0] == 403 and req("POST", "/setup", {"username": "", "password": "", "noSignIn": True})[0] == 403)
ok("POST", "/users", {"username": "boss", "role": "admin"}); first = ok("POST", "/users", {"username": "sam", "role": "operator"})["password"]
check("a key does not work as a password", enter(username="sam", password=op)[0] == 401)
r = enter(username="sam", password=first); check("the starting password only lets you choose your own", json.loads(r[1]) == {"next": "new-password"} and "set-cookie" not in r[2])
mine = "purple tractor sings"; r = enter(username="sam", password=first, newPassword=mine); k = json.loads(r[1])["secret"]; check("then the phone is set up, and still no sign-in", "set-cookie" not in r[2])
check("the starting password is dead", enter(username="sam", password=first)[0] == 401)
code = totp(k); s, t, h = enter(username="sam", password=mine, code=code); ck = h.get("set-cookie", ""); C = {"Cookie": ck.split(";")[0]}
check("the sign-in cookie is locked down", s == 200 and all(x in ck for x in ("HttpOnly", "Secure", "SameSite=Strict")), ck.split(";", 1)[1])
r = enter(username="sam", password=mine); check("a stolen password by itself is no use", json.loads(r[1]) == {"next": "code"} and "set-cookie" not in r[2] and k not in r[1])
check("a code cannot be used twice", enter(username="sam", password=mine, code=code)[0] == 400)
def took(u): t = time.time(); enter(src="10.9.0.2", username=u, password="wrong wrong wrong"); return time.time() - t
x, y = [took("sam") for _ in range(2)], [took("nobody-here") for _ in range(2)]; check("the time taken does not give away which names exist", abs(min(x) - min(y)) < .1, f"{min(x)*1000:.0f} and {min(y)*1000:.0f} ms"); enter(username="sam", password=mine, code=totp(k, 1))
check("nothing ever shows a secret", all(k not in req("GET", p, **A)[1] and "hash" not in req("GET", p, **A)[1] for p in ("/security", "/settings", "/events", "/status")))
check("an operator cannot touch accounts", all(req(m, p, {} if m == "POST" else None, **C)[0] == 403 for m, p in [("POST", "/users"), ("POST", "/users/1/reset"), ("DELETE", "/users/1"), ("GET", "/security")]))
check("the cookie works", req("GET", "/status", **C)[0] == 200)
check("a hostile site with the cookie is refused", req("POST", "/stations/1/actions/stop", Origin="https://evil.example", **C)[0] == 403 and req("POST", "/stations/1/actions/stop", Sec_Fetch_Site="cross-site", **C)[0] == 403)
check("a hostile site cannot listen in", req("GET", "/ws", Origin="https://evil.example", Upgrade="websocket", Connection="Upgrade", Sec_WebSocket_Version="13", Sec_WebSocket_Key="AAAAAAAAAAAAAAAAAAAAAA==", **C)[0] == 403)
check("DNS rebinding is refused", req("GET", "/status", Host="evil.example:8106", **A)[0] == 421)
check("our own page is allowed", req("POST", "/stations/1/actions/start", Origin=f"https://{IP}:8106", Sec_Fetch_Site="same-origin", **C)[0] == 200)
s, t, h = req("GET", "//"); csp = h.get("content-security-policy", ""); check("strict page headers", s == 200 and "script-src 'self';" in csp and "frame-ancestors 'none'" in csp and h.get("x-content-type-options") == "nosniff")
check("sign-out works", req("POST", "/sign-out", **C)[0] == 200 and req("GET", "/status", **C)[0] == 401)
# uploads
check("a huge body is refused elsewhere", req("PUT", "/settings", "x" * 300_000, **A)[0] == 413 and req("PUT", "/stations/1/playlist", "x" * 300_000, Content_Type="application/json", **A)[0] == 413)
check("files outside are never served", all(req("GET", p, **A)[0] in (400, 404) for p in ("//../../../../etc/passwd", "//%2e%2e/keys.json", "/stations/1/tapes/..%2f..%2f..%2fkeys/sound", "/stations/1/tapes/../../../keys.json/sound")))
check("a sly file name stays a name", create(1, "../../../../tmp/evil.wav", 5)[0] == 201 and any(u["name"] == "evil" for u in ok("GET", "/stations/1/tapes")["uploads"]))
check("only so many unfinished uploads", 429 in [create(1, f"n{i}.wav", 5)[0] for i in range(10)])
check("silly lengths", all(create(2, "x.wav", n)[0] in (400, 413) for n in ("0", "-5", "abc", 2**63, 2**64 + 5)))
check("wrong version of the standard", req("POST", "/stations/1/uploads", Upload_Length=5, **A)[0] == 412)
check("wrong kind of body", req("PATCH", f"/stations/2/uploads/{u2}", b"x", Tus_Resumable="1.0.0", Upload_Offset=0, **A)[0] == 415)
# guessing
r = [enter(src="10.9.0.66", username="boss", password=f"guess{i}")[0] for i in range(8)]; check("guessing is cut off", r[:5] == [401] * 5 and set(r[5:]) == {429}, r)
check("the guesser is in the log", "wrong username or password was used from 10.9.0.66" in req("GET", "/events", **A)[1])
# Whether the player accepts this version of TLS
def tls_ok(v):
    c = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT); c.check_hostname = False; c.verify_mode = ssl.CERT_NONE; c.set_ciphers("ALL:@SECLEVEL=0"); c.minimum_version = c.maximum_version = v
    try:
        with socket.create_connection((IP, 8106), 3) as s, c.wrap_socket(s) as t: return t.version()
    except OSError: return None
warnings.simplefilter("ignore"); check("TLS 1.3 yes, 1.1 and 1.0 no", tls_ok(ssl.TLSVersion.TLSv1_3) and not tls_ok(ssl.TLSVersion.TLSv1_1) and not tls_ok(ssl.TLSVersion.TLSv1))
r = [req("GET", "/status", src="10.9.0.66", X_Api_Key=KEY)[0]]; check("and a right key has to wait there too", r == [429])
# logos
png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" + (9).to_bytes(4, "big") * 2 + b"IEND\xaeB`\x82"
def logo(m, st, body=None, **h): return req(m, f"/stations/{st}/logo", body, **h)
check("only an admin may change a logo", [logo("PUT", 1, png, **w)[0] for w in (O, M, {})] == [403, 403, 401] and logo("DELETE", 1, **O)[0] == 403 and logo("PUT", 1, png, **A)[0] == 200)
check("an SVG, a web page and a huge file are not logos", [logo("PUT", 1, b, **A)[0] for b in (b"<svg onload=alert(1)>", b"<html>", png[:20], b"\x89PNG" + b"0" * 600000)] == [400, 400, 400, 413] and logo("GET", 1, **A)[2]["content-type"] == "image/png")
# floods
d0 = ok("GET", "/stations/1/status"); socks = []
for i in range(300):
    try: x = socket.create_connection((IP, 8106), 2, source_address=("10.9.0.66", 0)); x.send(b"\x16\x03"); socks.append(x)
    except OSError: pass
t = time.time(); s = req("GET", "/status", **A)[0]; check("others still get in during a flood", s == 200, f"{(time.time()-t)*1000:.0f} ms"); time.sleep(6); [x.close() for x in socks]
for i in range(300):
    try: x = socket.create_connection((IP, 8106), 2); x.send(os.urandom(200)); x.close()
    except OSError: pass
d = ok("GET", "/stations/1/status"); check("rubbish does no harm, and the tape kept playing", d["playing"] and d["dropouts"] == d0["dropouts"])
# keys
ids = {k["name"]: k["id"] for k in ok("GET", "/security")["keys"]}
us = {u["username"]: u["id"] for u in ok("GET", "/security")["users"]}
check("the last admin account cannot be removed", req("DELETE", f"/users/{us['boss']}", **A)[0] == 409)
ok("DELETE", f"/keys/{ids['Switcher']}"); check("a removed key stops at once, the rest carry on", req("GET", "/status", **O)[0] == 401 and req("GET", "/status", **M)[0] == 200)
# simple port and the allowed list
cfg = ok("GET", "/settings"); cfg["access"].update(simplePortOn=True, allowed=["10.9.0.2"]); ok("PUT", "/settings", cfg); time.sleep(1.5)
def plain(m, p):
    c = http.client.HTTPConnection(IP, 8107, timeout=3); c.request(m, "/api/v1" + p); r = c.getresponse(); return r.status, r.read().decode()
check("the simple port answers", plain("GET", "/stations/1/playing") == (200, "1") and plain("GET", "/stations/1/state") == (200, "playing") and plain("GET", "/stations/1/ready") == (200, "0"), "ready is 0: no output is set")
r = [plain(m, p)[0] for m, p in every + [x for x in own(1) if not x[1].endswith("/ready")] + [("POST", "/stations/1/ready"), ("POST", "/sign-in")]]; check("and can do nothing else", all(x in (404, 405) for x in r), r if 200 in r else "")
try: req("GET", "/me", src="10.9.0.66"); x = False
except (OSError, http.client.HTTPException): x = True
check("an address not on the list is hung up on", x)
# security turned off on purpose, and on again
cfg = ok("GET", "/settings"); cfg["access"]["signIn"] = "never"; ok("PUT", "/settings", cfg); time.sleep(1.5)
x, e = req("GET", "/settings")[0], req("GET", "/events")[1]; check("turned off: no key needed", x == 200 and "SIGN-INS WERE TURNED OFF" in e, (x, e[:300]))
check("but other web sites are still shut out", req("POST", "/stations/1/actions/stop", Origin="https://evil.example")[0] == 403 and req("GET", "/status", Host="evil.example:8106")[0] == 421)
cfg["access"]["signIn"] = "always"; req("PUT", "/settings", cfg); time.sleep(1.5); check("turned on: needed again", req("GET", "/settings")[0] == 401 and req("GET", "/settings", **A)[0] == 200)
check("still playing at the end", ok("GET", "/stations/1/state") == "playing")
sys.exit(bad)
