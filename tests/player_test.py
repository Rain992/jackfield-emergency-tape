#!/usr/bin/env python3
"""End-to-end test on this PC: big and broken uploads, playlists, crashes and restarts. Needs ffmpeg.
Run: python3 tests/player_test.py [program]     BIG=6 makes the big file 6 GB.
The Windows program can be tested with Wine: give a script that runs it, and ENGINE='jackfield-emergency-tape.exe --engine'."""
import base64, hashlib, http.client, json, os, shutil, signal, subprocess, sys, tempfile, time
BIN = sys.argv[1] if len(sys.argv) > 1 else "target/debug/jackfield-emergency-tape"
ENGINE = os.environ.get("ENGINE", BIN + " --engine")  # how the engine looks in the list of processes
W = tempfile.mkdtemp(prefix="obt-test-"); D = W + "/data"; bad = 0; P = None
def check(n, ok, i=""):
    global bad; bad |= not ok; print(("PASS " if ok else "FAIL ") + n, i, flush=True)
# One request to the player on this PC. Gives back the status, the answer and the headers.
def req(m, p, body=None, **h):
    c = http.client.HTTPConnection("localhost", 8105, timeout=60)
    h = {k.replace("_", "-"): str(v) for k, v in h.items()}
    if isinstance(body, dict): body = json.dumps(body); h["content-type"] = "application/json"
    c.request(m, p if p.startswith("/") else "/api/v1/" + p, body, h); r = c.getresponse(); t = r.read()
    try: t = json.loads(t)
    except ValueError: pass
    return r.status, t, {k.lower(): v for k, v in r.getheaders()}
# Starts the program as Windows would, and waits until it answers
def start():
    global P
    P = subprocess.Popen([BIN, "--background"], env={**os.environ, "OBT_DIR": D}, stderr=open(W + "/err", "a"))
    for _ in range(100):
        try: req("GET", "hello"); return
        except OSError: time.sleep(.1)
    sys.exit("did not start")
def stop(): req("POST", "stop"); P.wait(10)
# Makes a file with ffmpeg
def ff(name, *a):
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", *a, f"{W}/{name}"], check=True); return f"{W}/{name}"
T = {"tus-resumable": "1.0.0"}
# The two steps of a tus upload, and then a whole one
def create(s, name, n): return req("POST", f"stations/{s}/uploads", None, **T, upload_length=n, upload_metadata="filename " + base64.b64encode(name.encode()).decode())
def patch(u, at, b): return req("PATCH", u, b, **T, upload_offset=at, content_type="application/offset+octet-stream")
def upload(s, path, name=None):
    r = create(s, name or os.path.basename(path), os.path.getsize(path)); assert r[0] == 201, r
    u = r[2]["location"]; at = 0
    with open(path, "rb") as f:
        while b := f.read(8 << 20): r = patch(u, at, b); assert r[0] == 204, r; at += len(b)
    return u.split("/")[-1]
def tape(s, i): return next((t for t in req("GET", f"stations/{s}/tapes")[1]["tapes"] if t["id"] == i), None)
# Waits until a tape's check has finished
def checked(s, i, wait=600):
    for _ in range(wait * 5):
        t = tape(s, i)
        if t["state"] != "checking": return t
        time.sleep(.2)
    return t
def st(s=1): return req("GET", f"stations/{s}/status")[1]
def act(s, a, b=None): return req("POST", f"stations/{s}/actions/{a}", b)[0]
# Waits until something is true, and says whether it was in time
def until(f, secs=5):
    e = time.time() + secs
    while time.time() < e:
        if f(): return True
        time.sleep(.02)
    return False
try:
    os.makedirs(D); json.dump({"schemaVersion": 2, "access": {"signIn": "network"}}, open(D + "/settings.json", "w"))  # so this test needs no account
    start()
    s = req("GET", "settings")[1]
    check("a new station waits for Start", s["stations"][0]["play"]["autoStart"] is False)
    s["network"]["adapter"] = "127.0.0.1"  # an address works on Windows as well
    one = s["stations"][0]; one["name"] = "One"; one["play"]["autoStart"] = True; one["output"]["aes67"].update(enabled=True, address="239.69.9.1")
    two = json.loads(json.dumps(one)); two.update(id=2, name="Two"); two["play"].update(autoStart=False); two["output"]["aes67"]["address"] = "239.69.9.2"
    s["stations"].append(two); check("two stations", req("PUT", "settings", s)[0] == 200)
    check("nothing to play is said clearly", act(1, "start") == 409 and not st()["ready"] and until(lambda: any("no backup" in p for p in st()["problems"])))

    # Every kind of file, and what the check says about it
    tone = lambda hz, secs: ["-f", "lavfi", "-i", f"sine=frequency={hz}:duration={secs}", "-ac", "2"]
    a = ff("Tone A.wav", *tone(400, 6)); i = upload(1, a, "Tone \u00c4 \u2019A.wav"); t = checked(1, i)
    check("a WAV passes, and its name is kept", t["state"] == "ready" and t["name"] == "Tone \u00c4 \u2019A" and t["seconds"] == 6, t["name"])
    check("the SHA-256 is right", t["sha256"] == hashlib.sha256(open(a, "rb").read()).hexdigest())
    check("always running: the first tape starts by itself", until(lambda: st()["playing"] and st()["ready"]), st()["state"])
    check("the other station heard nothing of it", st(2)["items"] == 0 and req("GET", "stations/2/tapes")[1]["tapes"] == [])
    for name, args in {"b.mp3": ["-b:a", "192k"], "c.flac": ["-ar", "44100"], "d.m4a": ["-c:a", "aac"], "e.ogg": ["-c:a", "libvorbis"], "f.aiff": [], "g.mp2": [], "h.wav": ["-c:a", "pcm_s24le", "-ar", "96000"], "i.wav": ["-c:a", "pcm_f32le"], "j.aac": [], "k.m4a": ["-c:a", "alac"], "mono.wav": ["-ac", "1"]}.items():
        f = ff(name, *tone(500, 5), *args); t = checked(1, upload(1, f))
        check(f"{name} is accepted", t["state"] == "ready" and abs(t["seconds"] - 5) < .06, f'{t["kind"]} {t["seconds"]} s {t["lufs"]} LUFS {t["error"]}')

    # broken off part of the way
    f = open(a, "rb").read(); r = create(1, "resume.wav", len(f)); u = r[2]["location"]
    c = http.client.HTTPConnection("localhost", 8105); c.putrequest("PATCH", u)
    for k, v in {**T, "upload-offset": 0, "content-type": "application/offset+octet-stream", "content-length": len(f)}.items(): c.putheader(k, str(v))
    c.endheaders(); c.send(f[:300_000]); time.sleep(.5); c.sock.close(); time.sleep(.5)
    o = int(req("HEAD", u, **T)[2]["upload-offset"]); check("what arrived before a break is kept", o == 300_000, o)
    check("a wrong place is refused", patch(u, 5, b"x")[0] == 409)
    P.send_signal(signal.SIGTERM); subprocess.run(["pkill", "-f", ENGINE]); time.sleep(.5); start()
    o2 = int(req("HEAD", u, **T)[2]["upload-offset"]); check("and even after the program restarts", o2 == o)
    check("the end is accepted", patch(u, o, f[o:])[0] == 204); t = checked(1, u.split("/")[-1])
    check("and the file is whole", t["sha256"] == hashlib.sha256(f).hexdigest())
    check("too much is refused", patch(create(1, "x.wav", 10)[2]["location"], 0, b"x" * 11)[0] == 400)
    for u in req("GET", "stations/1/tapes")[1]["uploads"]: check("cancelling", req("DELETE", f"stations/1/uploads/{u['id']}", **T)[0] == 204)
    check("too big is refused at the start", create(1, "x.wav", 11 * 10**9)[0] == 413)
    s["general"]["maxFileGb"] = 1000; req("PUT", "settings", s)
    check("more than the disk holds is refused", create(1, "x.wav", 900 * 10**9)[0] == 507)
    check("other kinds of file are refused", create(1, "x.exe", 10)[0] == 415 and create(1, "x.html", 10)[0] == 415)

    # hostile files, while station 1 plays
    d0 = st()["dropouts"]; good = open(f"{W}/c.flac", "rb").read(); wav = open(a, "rb").read()
    evil = {"random.mp3": os.urandom(200_000), "zeros.wav": bytes(100_000), "short.flac": good[:3000], "riff.wav": wav[:22] + b"\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff" + wav[34:90000], "liar.flac": wav[:50000], "page.mp3": b"<script>alert(1)</script>" * 100, "mix.m4a": open(f"{W}/d.m4a", "rb").read()[:500] + os.urandom(5000)}
    for k, b in evil.items():
        open(f"{W}/{k}", "wb").write(b); t = checked(1, upload(1, f"{W}/{k}")); print("    ", k, "->", t["state"], t["error"])
        check(f"{k} cannot be put on air", t["state"] == "bad" and req("PUT", "stations/1/playlist", {"items": [t["id"]]})[0] == 409 or k in ("liar.flac", "short.flac"))
    check("the station played on through all that", st()["playing"] and st()["dropouts"] == d0 and P.poll() is None)

    # playlist and buttons, on station 2
    ids = [upload(2, ff(f"t{n}.wav", *tone(300 + n * 100, 20))) for n in range(3)]; [checked(2, i) for i in ids]
    check("only the first goes on by itself", req("GET", "stations/2/playlist")[1]["items"] == ids[:1])
    check("a playlist of three", req("PUT", "stations/2/playlist", {"items": ids})[0] == 200)
    check("a tape in use cannot be deleted", req("DELETE", f"stations/2/tapes/{ids[0]}")[0] == 409)
    check("another station's tape cannot be used", req("PUT", "stations/2/playlist", {"items": [i]})[0] == 409)
    check("ready, waiting for Start", until(lambda: st(2)["ready"]) and st(2)["state"] == "stopped")
    t0 = time.time(); act(2, "start"); check("starts at once", until(lambda: st(2)["playing"] and st(2)["levelDb"][0] > -60), f"{(time.time()-t0)*1000:.0f} ms")
    act(2, "next"); check("next", until(lambda: st(2)["item"] == 2)); act(2, "next"); act(2, "next"); check("next goes round", until(lambda: st(2)["item"] == 1))
    act(2, "previous"); check("previous goes round", until(lambda: st(2)["item"] == 3))
    check("play a chosen place", act(2, "play", {"item": 2, "at": 15}) == 200 and until(lambda: st(2)["item"] == 2 and st(2)["position"] >= 15), st(2)["position"])
    check("runs on into the next tape", until(lambda: st(2)["item"] == 3, 7) and st(2)["dropouts"] == 0)
    check("nonsense places are refused", act(2, "play", {"item": 9}) == 400 and act(2, "play", {"item": 0}) == 400 and act(2, "play", {"item": 1, "at": -1}) == 400 and act(2, "explode") == 404)
    act(2, "stop"); check("fades, then is ready at the top", until(lambda: st(2)["state"] == "stopping") and until(lambda: st(2)["state"] == "stopped" and st(2)["item"] == 1 and st(2)["ready"]))
    s["stations"][1]["play"].update(repeat=False, startFrom="here"); req("PUT", "settings", s)
    act(2, "play", {"item": 3, "at": 18}); until(lambda: st(2)["playing"]); check("stops at the end when it should not go round", until(lambda: st(2)["state"] == "stopped", 5) and until(lambda: st(2)["item"] == 1 and st(2)["ready"]), st(2)["item"])
    act(2, "start"); time.sleep(2); act(2, "stop"); until(lambda: st(2)["state"] == "stopped"); p = st(2)["position"]; act(2, "start"); time.sleep(.3); check("carries on from where it stopped", p > 2 and st(2)["position"] >= p, p)

    # a crash, and a file that goes missing
    e = subprocess.run(["pgrep", "-f", ENGINE], capture_output=True, text=True).stdout.split()[0]; t0 = time.time(); os.kill(int(e), signal.SIGKILL)
    def back():
        try: return st(1)["playing"] and st(2)["playing"]
        except OSError: return False
    check("both stations are back after a crash, even the one started by hand", until(back, 10), f"{time.time()-t0:.2f} s")
    os.rename(f"{D}/tapes/2/{ids[1]}.wav", W + "/gone"); act(2, "play", {"item": 1, "at": 19}); check("a missing file is skipped", until(lambda: st(2)["item"] == 3, 5) and any("skipped" in e["text"] for e in req("GET", "events")[1]))
    os.rename(W + "/gone", f"{D}/tapes/2/{ids[1]}.wav")

    # listening in the browser
    r = req("GET", f"stations/2/tapes/{ids[0]}/sound", range="bytes=0-99"); check("listening", r[0] == 206 and len(r[1]) == 100 and r[1][:4] == b"RIFF" and r[2]["content-type"] == "audio/wav")
    check("listening past the end", req("GET", f"stations/2/tapes/{ids[0]}/sound", range="bytes=99999999999-")[0] == 416 and req("GET", f"stations/2/tapes/{ids[0]}/sound", range="bytes=50-10")[0] in (206, 416))

    # a really big one
    gb = float(os.environ.get("BIG", 2)); secs = int(gb * 1e9 / (48000 * 6))
    big = ff("big.wav", "-f", "lavfi", "-i", "anoisesrc=color=pink:amplitude=0.2:sample_rate=48000", "-t", str(secs), "-ac", "2", "-c:a", "pcm_s24le", "-rf64", "auto")
    d0 = [st(1)["dropouts"], st(1)["lateBlocks"]]; t0 = time.time(); i = upload(1, big); up = time.time() - t0
    pid = subprocess.run(["pgrep", "-f", ENGINE], capture_output=True, text=True).stdout.split()[0]
    mem = int(next(l for l in open(f"/proc/{pid}/status") if l.startswith("VmHWM")).split()[1]) // 1024
    t0 = time.time(); t = checked(1, i, 1800)
    check(f"a {os.path.getsize(big)/1e9:.1f} GB file", t["state"] == "ready" and abs(t["seconds"] - secs) < .1, f"uploaded in {up:.0f} s, checked in {time.time()-t0:.0f} s, {t['seconds']/3600:.1f} hours, {t['lufs']} LUFS, most memory {mem} MB")
    check("and nothing on air noticed", st(1)["dropouts"] == d0[0], f'late blocks {st(1)["lateBlocks"]-d0[1]}')
    req("PUT", "stations/1/playlist", {"items": [i]}); act(1, "play", {"item": 1, "at": secs - 5}); check("jumps to near its end, and loops", until(lambda: st(1)["position"] > secs - 5) and until(lambda: st(1)["position"] < 5 and st(1)["playing"], 9) and st(1)["dropouts"] == d0[0])

    s = req("GET", "settings")[1]; s["stations"] = s["stations"][:1]; req("PUT", "settings", s)
    check("a removed station's tapes are put aside", not os.path.exists(D + "/tapes/2") and any("station-2" in f for f in os.listdir(D + "/removed")))
    s["stations"].append(two); req("PUT", "settings", s); check("a new station with an old number starts empty", st(2)["items"] == 0)
    stop(); check("stops when told to", P.returncode == 0)
finally:
    subprocess.run(["pkill", "-f", ENGINE.split(" ")[0]]); print(open(D + "/events.log").read()[-3500:]); shutil.rmtree(W)
sys.exit(bad)
