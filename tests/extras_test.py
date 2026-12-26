#!/usr/bin/env python3
"""Jingles, overlapping tracks and messages, on this PC. Listens to the AES67 stream itself. Needs ffmpeg and numpy.
Run: python3 tests/extras_test.py [program]"""
import base64, http.server, json, os, socket, struct, subprocess, sys, tempfile, threading, time, urllib.request as U
import numpy as np
BIN = sys.argv[1] if len(sys.argv) > 1 else "target/debug/jackfield-emergency-tape"
W = tempfile.mkdtemp(prefix="obt-test-"); D = W + "/data"; os.makedirs(D); bad = 0
def check(n, ok, i=""):
    global bad; bad |= not ok; print(("PASS " if ok else "FAIL ") + n, i, flush=True)
# One request to the player on this PC
def req(m, p, b=None, **h):
    if isinstance(b, dict): b = json.dumps(b).encode(); h["content_type"] = "application/json"
    r = U.Request("http://localhost:8105" + (p if p.startswith("/") else "/api/v1/" + p), b, {k.replace("_", "-"): str(v) for k, v in h.items()}, method=m)
    try: x = U.urlopen(r); t = x.read(); s = x.status; hd = x.headers
    except U.HTTPError as e: t = e.read(); s = e.code; hd = e.headers
    try: t = json.loads(t)
    except ValueError: pass
    return s, t, hd
# Waits until something is true, and says whether it was in time
def until(f, secs=8):
    e = time.time() + secs
    while time.time() < e:
        if f(): return True
        time.sleep(.02)
    return False
st = lambda: req("GET", "stations/1/status")[1]
# Makes a sound with ffmpeg, uploads it and waits for its check
def upload(name, src, *a):
    f = f"{W}/{name}"; subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-f", "lavfi", "-i", src, *a, "-ac", "2", "-ar", "48000", f], check=True); b = open(f, "rb").read()
    r = req("POST", "stations/1/uploads", b"", tus_resumable="1.0.0", upload_length=len(b), upload_metadata="filename " + base64.b64encode(name.encode()).decode()); u = r[2]["location"]
    req("PATCH", u, b, tus_resumable="1.0.0", upload_offset=0, content_type="application/offset+octet-stream"); i = u.split("/")[-1]
    until(lambda: next(t for t in req("GET", "stations/1/tapes")[1]["tapes"] if t["id"] == i)["state"] == "ready", 30); return i
got = []
# A pretend studio display, which keeps every message it is sent in `got`
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(s): got.append((s.path, s.headers["content-type"], s.rfile.read(int(s.headers["content-length"])).decode())); s.send_response(200); s.end_headers()
    def log_message(s, *a): pass
threading.Thread(target=http.server.ThreadingHTTPServer(("127.0.0.1", 8999), H).serve_forever, daemon=True).start()
json.dump({"schemaVersion": 2, "access": {"signIn": "network"}}, open(D + "/settings.json", "w"))
P = subprocess.Popen([BIN, "--engine"], env={**os.environ, "OBT_DIR": D}, stderr=subprocess.DEVNULL); time.sleep(1.5)
try:
    # One place to send messages. The second one below cannot be reached, on purpose.
    msg = lambda **k: {"name": "Display", "enabled": True, "via": "post", "address": "http://127.0.0.1:8999/song", "format": "json", "song": '{"a":"{artist}","t":"{title}"}', "stopped": "off", **k}
    s = req("GET", "settings")[1]; s["network"]["adapter"] = "127.0.0.1"; o = s["stations"][0]; o["output"]["aes67"].update(enabled=True, address="239.69.9.1"); o["play"]["normalise"] = False
    o["messages"] = [msg(), msg(name="Broken", address="http://127.0.0.1:9/x"), msg(name="Alarm", address="http://127.0.0.1:8999/alarm", format="form", song="", stopped="", problem="p={problem}", problemOver="ok=1")]
    check("settings", req("PUT", "settings", s)[0] == 200)
    check("a problem is told", until(lambda: any(g[0] == "/alarm" and "no%20backup" in g[2] for g in got), 12), got[-1:])
    # 12 s tracks: steady for 7 s, then a 5 s fade. Each has its own tone. A 2 s jingle.
    trk = lambda hz: f"sine=frequency={hz}:duration=12,volume=3,afade=t=out:st=7:d=5"
    a = upload("a.flac", trk(500), "-metadata", 'artist=The "Quotes" & Co', "-metadata", "title=First"); b = upload("Someone - Second.flac", trk(900)); c = upload("c.flac", trk(1300)); j = upload("jingle.wav", "sine=frequency=2500:duration=2,volume=3")
    check("the end of the problem is told", until(lambda: any(g[0] == "/alarm" and g[2] == "ok=1" for g in got), 12))
    t = {t["id"]: t for t in req("GET", "stations/1/tapes")[1]["tapes"]}; check("tags are read", t[a]["artist"] == 'The "Quotes" & Co' and t[a]["title"] == "First")
    mix = t[a]["mixAt"]; check("the mix point is in the fade", 8 < mix < 12, mix)
    check("jingles", req("PUT", "stations/1/jingles", {"items": [j]})[0] == 200 and req("DELETE", f"stations/1/tapes/{j}")[0] == 409)
    req("PUT", "stations/1/playlist", {"items": [a, b, c]}); s["stations"][0]["play"].update(overlap=True, jingleEvery=2); check("options", req("PUT", "settings", s)[0] == 200)
    # Record the stream while the playlist goes round, and note what the status says is playing
    rec = []; stop = threading.Event(); k = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); k.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); k.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20); k.bind(("239.69.9.1", 5004)); k.setsockopt(0, socket.IP_ADD_MEMBERSHIP, socket.inet_aton("239.69.9.1") + socket.inet_aton("127.0.0.1")); k.settimeout(.5)
    def listen():
        while not stop.is_set():
            try: rec.append(k.recv(2000))
            except socket.timeout: pass
    threading.Thread(target=listen, daemon=True).start()
    got.clear(); req("POST", "stations/1/actions/restart"); seen = []; e = time.time() + 53
    while time.time() < e:
        x = st(); n = (x["item"], x["tape"]["name"], x["jingle"])
        if not seen or seen[-1] != n: seen.append(n)
        time.sleep(.05)
    stop.set(); check("a jingle after every two tracks, then on with the list", [n[1] for n in seen][:6] == ["a", "Someone - Second", "jingle", "c", "a", "jingle"] and [n[2] for n in seen][:6] == [False, False, True, False, False, True], seen)
    # What was sent, and then what was really heard
    songs = [g[2] for g in got if g[0] == "/song"]; check("each song is told, but not the jingles", songs[:4] == ['{"a":"The \\"Quotes\\" & Co","t":"First"}', '{"a":"Someone","t":"Second"}', '{"a":"","t":"c"}', '{"a":"The \\"Quotes\\" & Co","t":"First"}'], songs[:4])
    r = np.frombuffer(b"".join(p[12:] for p in rec), np.uint8).reshape(-1, 6).astype(np.int32); v = ((r[:, 0] << 24 | r[:, 1] << 16 | r[:, 2] << 8) >> 8) / 8388608
    def lev(hz):  # level of one tone in each 100 ms
        x = v[:len(v) // 4800 * 4800].reshape(-1, 4800); q = np.exp(-2j * np.pi * hz * np.arange(4800) / 48000); return 20 * np.log10(np.abs(x @ q) / 2400 + 1e-9)
    A, B, J = lev(500), lev(900), lev(2500); on = lambda z, at=-40: int((z > at).argmax()); gap = (on(B) - on(A)) / 10
    check("the second track starts at the first one's mix point", abs(gap - mix) < .25, f"{gap:.1f} s after it, mix point {mix}")
    both = ((A > -40) & (B > -40)).sum() / 10; check("both are heard together while it fades", both > .5, f"{both:.1f} s")
    check("the jingle is heard at full level", J.max() > -12, f"{J.max():.0f} dB"); check("nothing clips or clicks", np.abs(v).max() < .99 and np.abs(np.diff(v)).max() < .2, f"{np.abs(v).max():.2f}, step {np.abs(np.diff(v)).max():.3f}")
    check("no gap anywhere", (np.abs(v[on(A) * 4800 + 4800:]).reshape(-1)[: 40 * 48000].reshape(-1, 480).max(1) > .003).all()); check("nothing dropped out", st()["dropouts"] == 0)
    # Stopping, a place that cannot be reached, and the Test button
    got.clear(); req("POST", "stations/1/actions/stop"); check("stopping is told", until(lambda: ("/song", "application/json", "off") in got))
    ev = [e["text"] for e in req("GET", "events")[1]]; check("a broken one is logged once, without its address", sum("Broken" in e for e in ev) == 1 and not any("127.0.0.1:9" in e for e in ev))
    r = req("POST", "stations/1/message-test", {"message": msg(), "what": "song"}); check("test button", r[0] == 200 and "Test Title" in r[1]["reply"], r[1]); check("test of a broken one says why", req("POST", "stations/1/message-test", {"message": msg(address="http://127.0.0.1:9/x"), "what": "song"})[0] == 409)
    req("POST", "stations/1/actions/next"); check("next after a jingle goes on, not back", until(lambda: st()["item"] is not None))
    check("overlap can be turned off again", (s["stations"][0]["play"].update(overlap=False), req("PUT", "settings", s)[0])[1] == 200)
finally: req("POST", "stop"); P.wait(10)
sys.exit(bad)
