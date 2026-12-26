#!/usr/bin/env python3
"""Primary and secondary, as two real copies on two pretend PCs, recorded from a third. Run tests/run_pair.sh"""
import base64, http.client, io, json, os, shutil, signal, socket, ssl, struct, subprocess, sys, tempfile, threading, time, wave
import numpy as np
EXE = os.path.abspath("target/debug/jackfield-emergency-tape"); TLS = ssl._create_unverified_context(); bad = 0
def check(n, good, info=""):
    global bad; bad += not good; print(("PASS " if good else "FAIL ") + n, info, flush=True)
# Waits until something is true, and says whether it was in time. A PC that does not answer counts as not yet.
def wait(f, t=15):
    end = time.time() + t
    while time.time() < end:
        try:
            if f(): return True
        except (OSError, http.client.HTTPException, AssertionError): pass
        time.sleep(.05)
    return False
# One pretend PC with its own network and its own copy of the player
class PC:
    def __init__(s, n, name):
        s.n, s.ip, s.name, s.dir, s.key, s.p = n, f"10.8.0.{n}", name, tempfile.mkdtemp(), "", None
        json.dump({"schemaVersion": 2, "network": {"adapter": "net0"}, "access": {"signIn": "network"}}, open(s.dir + "/settings.json", "w")); s.start(); time.sleep(1)
        s.key = json.loads(s.local("POST", "/keys", '{"name":"Admin","role":"admin"}'))["key"]
        c = json.loads(s.local("GET", "/settings")); c["access"].update(network=True, adapter="net0"); s.local("PUT", "/settings", json.dumps(c)); time.sleep(1)
    def start(s): s.p = subprocess.Popen(["ip", "netns", "exec", f"jet{s.n}", EXE], env={"OBT_DIR": s.dir, "PATH": os.environ["PATH"], "COMPUTERNAME": s.name}, start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    def kill(s):  # the power goes
        os.killpg(s.p.pid, signal.SIGKILL); s.p.wait()
    # A request made on that PC itself, which needs no key
    def local(s, m, p, b=None): return subprocess.run(["ip", "netns", "exec", f"jet{s.n}", "curl", "-s", "-X", m, "-H", "content-type: application/json", *(["-d", b] if b else []), "http://localhost:8105/api/v1" + p], capture_output=True, text=True).stdout
    # A request over the network, as another PC would make it
    def req(s, m, p, b=None, key=None, **h):
        c = http.client.HTTPSConnection(s.ip, 8106, timeout=5, context=TLS); h = {k.replace("_", "-"): str(v) for k, v in h.items()}
        if isinstance(b, dict): b = json.dumps(b); h["Content-Type"] = "application/json"
        if key != "": h["X-Api-Key"] = key or s.key
        c.request(m, "/api/v1" + p, b, h); r = c.getresponse(); return r.status, r.read()
    def ok(s, m, p, b=None):
        c, t = s.req(m, p, b); assert c < 300, (s.name, m, p, c, t); return json.loads(t)
    @property
    def pair(s): return s.ok("GET", "/status")["pair"]
    def st(s, n=1): return s.ok("GET", f"/stations/{n}/status")
    def playing(s, n=1): return s.st(n)["state"] == "playing"
    def upload(s, station, name, data):
        c = http.client.HTTPSConnection(s.ip, 8106, timeout=20, context=TLS); h = {"X-Api-Key": s.key, "Tus-Resumable": "1.0.0"}
        c.request("POST", f"/api/v1/stations/{station}/uploads", None, {**h, "Upload-Length": str(len(data)), "Upload-Metadata": "filename " + base64.b64encode(name.encode()).decode()}); r = c.getresponse(); r.read(); u = r.headers["location"]
        for i in range(0, len(data), 1 << 20):
            c.request("PATCH", u, data[i:i + (1 << 20)], {**h, "Upload-Offset": str(i), "Content-Type": "application/offset+octet-stream"}); r = c.getresponse(); r.read(); assert r.status == 204
        i = u.split("/")[-1]; assert wait(lambda: next(t for t in s.ok("GET", f"/stations/{station}/tapes")["tapes"] if t["id"] == i)["state"] == "ready", 60); return i
    def log(s): return open(s.dir + "/events.log").read()
# Everything heard on the stream: when, from which address, and the sound of the left channel
rec = []; done = False
def recorder():
    a = "239.69.8.1"; s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20); s.bind((a, 5004))
    s.setsockopt(socket.IPPROTO_IP, socket.IP_ADD_MEMBERSHIP, socket.inet_aton(a) + socket.inet_aton("10.8.0.1")); s.settimeout(.2)
    while not done:
        try: b, f = s.recvfrom(2000)
        except socket.timeout: continue
        x = np.frombuffer(b[12:], np.uint8).reshape(-1, 6)[:, :3].astype(np.int32); rec.append((time.time(), f[0], ((x[:, 0] << 24 | x[:, 1] << 16 | x[:, 2] << 8) >> 8) / 8388608))
# Which PCs sent anything between two moments
def senders(frm, to=None): return {f for t, f, _ in list(rec) if t >= frm and (to is None or t < to)}
def gap(frm, to=None):  # the longest silence, and the longest time both were sending
    r = [x for x in list(rec) if x[0] >= frm and (to is None or x[0] < to)]; loud = [t for t, _, x in r if np.abs(x).max() > .001]
    last, both = {}, 0
    a, b = [[t for t, f, _ in r if f == ip] for ip in ("10.8.0.2", "10.8.0.3")]
    if a and b: both = max(0, min(a[-1], b[-1]) - max(a[0], b[0]))
    return max(np.diff(loud + [r[-1][0]]), default=99) if loud else 99, both
LONG = 48000 * 120; T = np.arange(LONG) / 48000; SWEEP = .4 * np.sin(2 * np.pi * (200 * T + 20 * T * T / 2))  # the pitch says where in the tape it is
def where(at):  # seconds into the sweep of what was heard at this time
    x = np.concatenate([x for t, _, x in list(rec) if at <= t < at + .1])[:4096]; f = np.abs(np.fft.rfft(x * np.hanning(len(x)), 1 << 16)).argmax() * 48000 / (1 << 16); return (f - 200) / 20
def wav(x):
    b = io.BytesIO(); w = wave.open(b, "wb"); w.setnchannels(2); w.setsampwidth(2); w.setframerate(48000); w.writeframes((np.stack([x, x], 1) * 32767).round().astype("<i2").tobytes()); w.close(); return b.getvalue()

# MR1 becomes the primary and MR2 the secondary. The two other pair tests use everything above this line.
A, B = PC(2, "MR1"), PC(3, "MR2"); threading.Thread(target=recorder, daemon=True).start()
try:
    # What was on the secondary before
    old = B.upload(1, "old.wav", wav(SWEEP[:48000]))
    c = A.ok("GET", "/settings"); one = c["stations"][0]; one["name"] = "Example FM"; one["play"].update(normalise=False); one["output"]["aes67"].update(enabled=True, address="239.69.8.1", name="Example Tape")
    two = json.loads(json.dumps(one)); two.update(id=2, name="Jack only"); two["output"]["aes67"].update(enabled=False, address="239.69.8.2"); c["stations"] = [one, two]; A.ok("PUT", "/settings", c)
    a = A.upload(1, "sweep.wav", wav(SWEEP)); A.upload(2, "two.wav", wav(SWEEP[:480000]))
    png = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="); check("a logo is accepted", A.req("PUT", "/stations/1/logo", png)[0] == 200)
    # ---- who may do what
    check("a code only comes from a primary", A.req("POST", "/pair/code")[0] == 409)
    c = A.ok("GET", "/settings"); c["pair"]["role"] = "secondary"; check("nobody becomes a secondary without a code", A.req("PUT", "/settings", c | {"pair": c["pair"] | {"address": "10.8.0.3"}})[0] == 409)
    c["pair"]["role"] = "primary"; c["access"]["encrypt"] = False; check("a primary must be encrypted", A.req("PUT", "/settings", c)[0] == 400)
    c["access"]["encrypt"] = True; A.ok("PUT", "/settings", c); time.sleep(1)
    op = A.ok("POST", "/keys", {"name": "Op", "role": "operator", "stations": []})["key"]; man = A.ok("POST", "/keys", {"name": "Man", "role": "manager", "stations": []})["key"]
    check("only an admin may make a code, join or hand over", all(A.req("POST", "/pair/" + w, {"address": "1.2.3.4", "code": "x"}, k)[0] == 403 for w in ("code", "join", "hand") for k in (op, man)))
    old_code = A.ok("POST", "/pair/code")["code"]; code = A.ok("POST", "/pair/code")["code"]; key, pin = code.split(".")
    machine = [("POST", "/pair/hello"), ("POST", "/pair/beat"), ("GET", "/pair/bundle"), ("GET", f"/pair/file/1/{a}")]
    check("an admin key does not open the secondary's paths", all(A.req(m, p, {})[0] == 401 for m, p in machine))
    A.kill(); A.start(); wait(lambda: A.pair) # clears the count of wrong tries
    check("an older code no longer works", A.req("GET", "/pair/bundle", key="", X_Pair_Key=old_code.split(".")[0])[0] == 401)
    check("the pairing key opens nothing else", all(A.req("GET", p, key="", X_Pair_Key=key)[0] == 401 for p in ("/status", "/settings", "/pair/code", "/security", "/pair/fil", "/pair/../settings")) and A.req("GET", "/status", key=key)[0] == 401)
    check("the pairing key does not work without encryption", A.local("GET", "/pair/bundle").find("encrypted") > 0)
    s, t = A.req("GET", "/pair/bundle", key="", X_Pair_Key=key); check("the pairing key opens the copy", s == 200 and b"sweep" in t)
    check("nothing outside the tapes can be fetched", all(A.req("GET", f"/pair/file/1/{n}", key="", X_Pair_Key=key)[0] == 404 for n in ("library.json", "..%2f..%2fkeys.json", "..%2flibrary.json")))
    check("no secret is in the settings, status or log", all(key not in x and pin not in x for x in (json.dumps(A.ok("GET", "/settings")), A.log())) and key not in json.dumps(A.ok("GET", "/status")))
    s, t = B.req("POST", "/pair/join", {"address": A.ip, "code": key + "." + "A" * 43}); check("an impostor with the wrong certificate is refused", s == 400 and b"something else" in t, t)
    s, t = B.req("POST", "/pair/join", {"address": "10.8.0.99", "code": code}); check("a wrong address says so", s == 400, t)
    # ---- pairing
    A.ok("POST", "/stations/1/actions/start"); wait(A.playing); wait(lambda: A.ok("GET", "/status")["clock"]["locked"], 30)
    s, t = B.req("POST", "/pair/join", {"address": A.ip, "code": code}); check("the secondary joins", s == 200 and json.loads(t)["name"] == "MR1", t)
    keep, B.key = B.key, A.key
    check("everything is copied, accounts too", wait(lambda: B.pair["copied"] and len(B.ok("GET", "/stations/1/tapes")["tapes"]) == 1, 30), B.pair)
    check("its own old key has gone", B.req("GET", "/status", key=keep)[0] == 401)
    check("the settings are the same", [x["name"] for x in B.ok("GET", "/settings")["stations"]] == ["Example FM", "Jack only"])
    check("the tapes are the same, byte for byte", open(f"{A.dir}/tapes/1/{a}.wav", "rb").read() == open(f"{B.dir}/tapes/1/{a}.wav", "rb").read()); check("and the logo", B.req("GET", "/stations/1/logo")[1] == png)
    check("what was on it is put aside, not deleted", any(f.startswith(old) for _, _, fs in os.walk(B.dir + "/removed") for f in fs))
    s = B.st(); check("the secondary waits, and says so", s["standby"] and not s["ready"] and s["state"] != "playing" and B.pair["role"] == "secondary" and not B.pair["active"])
    check("its buttons are refused", B.req("POST", "/stations/1/actions/start")[0] == 409 and B.req("POST", "/stations/2/actions/start")[0] == 409); check("changes must be made on the primary", B.req("PUT", "/stations/1/playlist", {"items": []})[0] == 409 and B.req("POST", "/keys", {"name": "x", "role": "admin"})[0] == 409)
    check("equipment is told where the other one is", A.st()["pair"]["otherAddress"] == "10.8.0.3:8106" and B.st()["pair"]["otherAddress"] == "10.8.0.2:8106" and len(B.st()["pair"]["otherFingerprint"]) == 43)
    check("only the primary sends", senders(time.time() - 3) == {A.ip}, senders(time.time() - 3)); check("only the primary is announced", sum(x["ours"] for x in B.ok("GET", "/streams")) == 0)
    b = A.upload(1, "extra.wav", wav(SWEEP[:96000])); check("a new tape is copied by itself", wait(lambda: len(B.ok("GET", "/stations/1/tapes")["tapes"]) == 2)); A.ok("PUT", "/stations/1/playlist", {"items": [a]})
    A.req("DELETE", f"/stations/1/tapes/{b}"); check("and a deleted one goes", wait(lambda: len(B.ok("GET", "/stations/1/tapes")["tapes"]) == 1))
    # ---- the power goes
    A.ok("POST", "/stations/2/actions/start"); A.ok("POST", "/stations/1/actions/restart"); time.sleep(12); before = where(time.time() - 1); t0 = time.time(); A.kill()
    check("the secondary takes over", wait(lambda: B.pair["active"], 10), f"{time.time() - t0:.1f} s"); time.sleep(4); g, both = gap(t0 - 2)
    check("the gap is short", g < 2.5, f"{g:.2f} s"); t = time.time() - 1; now = where(t); off = now - (before + t - (t0 - 1)); check("it carries on from the same place", abs(off) < .6, f"{off:+.2f} s"); check("it is ready, and still leaves the jack-only station", B.st()["ready"] and not B.playing(2))
    check("it says why", "could not be seen" in B.log() and B.pair["took"]["why"] != "")
    # ---- the primary returns
    A.start(); t1 = time.time(); check("the primary comes back and waits", wait(lambda: A.pair["other"]["active"] and not A.pair["active"], 15)); time.sleep(12)
    check("it does not take the tape back in the middle", not A.pair["active"] and senders(t1) == {B.ip}, senders(t1)); check("the jack-only station plays on the primary again", A.playing(2)); check("the primary's button is refused while it waits", A.req("POST", "/stations/1/actions/stop")[0] == 409)
    c = A.ok("GET", "/settings"); c["pair"]["role"] = "alone"; check("the primary cannot leave while the secondary plays", A.req("PUT", "/settings", c)[0] == 409)
    t2 = time.time(); before = where(t2 - 1); A.ok("POST", "/pair/hand"); check("Hand back", wait(lambda: A.pair["active"] and not B.pair["active"]), f"{time.time() - t2:.1f} s"); time.sleep(3); g, both = gap(t2 - 1); check("handing back is quick, and never both at once", g < 1.2 and both < .05, f"gap {g:.2f} s, both {both:.2f} s")
    t = time.time() - 1; off = where(t) - (before + t - (t2 - 1)); check("from the same place", abs(off) < 1, f"{off:+.2f} s")
    t2 = time.time(); B.ok("POST", "/pair/hand"); check("Hand over, pressed on the secondary", wait(lambda: B.pair["active"] and not A.pair["active"])); time.sleep(3); g, both = gap(t2 - 1); check("also quick", g < 1.5 and both < .05, f"gap {g:.2f} s, both {both:.2f} s"); check("the jack-only station played on", A.playing(2))
    # ---- stopping gives it back by itself
    B.ok("POST", "/stations/1/actions/stop"); check("when it is stopped, the primary has it back by itself", wait(lambda: A.pair["active"] and not B.pair["active"], 20) and not A.playing())
    # ---- a program fault: the supervisor starts it again
    A.ok("POST", "/stations/1/actions/restart"); time.sleep(5)
    # ---- the primary cannot be reached, but still plays
    A.req("POST", "/stations/1/actions/start"); r = ["ip", "netns", "exec", "jet3", "iptables", "-I", "INPUT", "-p", "tcp", "--sport", "8106", "-j", "DROP"]
    if subprocess.run(r, capture_output=True).returncode == 0:
        t3 = time.time(); time.sleep(6); check("if only the link breaks, the secondary hears the stream and stays quiet", not B.pair["active"] and senders(t3) == {A.ip}, B.pair["problem"]); r[5] = "-D"; subprocess.run(r); check("and it says so until the link returns", wait(lambda: not B.pair["problem"], 10))
    else: print("SKIP iptables is not here")
    # ---- cables
    t4 = time.time(); subprocess.run(["ip", "link", "set", "jetv2", "down"]); check("the primary's cable is pulled: the secondary takes over", wait(lambda: B.pair["active"], 10)); time.sleep(4); g, _ = gap(t4 - 2); check("the gap is short", g < 2.5, f"{g:.2f} s")
    t5 = time.time(); subprocess.run(["ip", "link", "set", "jetv2", "up"]); check("the cable is back: one of them gives way", wait(lambda: A.pair["active"] != B.pair["active"], 15)); time.sleep(5); g, both = gap(t5 - 1); check("without a real gap, and soon only one sends", g < 1.2 and len(senders(time.time() - 2)) == 1, f"gap {g:.2f} s, both {both:.2f} s, now {senders(time.time() - 2)}")
    if B.pair["active"]: A.ok("POST", "/pair/hand"); wait(lambda: A.pair["active"])
    t6 = time.time(); subprocess.run(["ip", "link", "set", "jetv3", "down"]); time.sleep(5); subprocess.run(["ip", "link", "set", "jetv3", "up"]); check("the secondary's cable is pulled and returned: the primary never stops", wait(lambda: not B.pair["active"] and A.pair["active"] and B.pair["other"]["seen"], 15)); time.sleep(2); g, both = gap(t6); check("not even for a moment", g < .3, f"gap {g:.2f} s, both {both:.2f} s")
    # ---- a power cut to both
    A.kill(); B.kill(); t7 = time.time(); B.start(); A.start(); check("after a power cut to both, the right station plays again", wait(lambda: A.playing() and A.pair["active"] and not B.pair["active"], 20), f"{time.time() - t7:.1f} s"); time.sleep(3); check("from one PC only", len(senders(time.time() - 2)) == 1)
    # ---- the secondary leaves
    c = B.ok("GET", "/settings"); c["pair"]["role"] = "alone"; B.ok("PUT", "/settings", c); time.sleep(3); check("a secondary that leaves does not play over the primary", senders(time.time() - 2) == {A.ip} and not B.ok("GET", "/settings")["stations"][0]["output"]["aes67"]["enabled"])
finally:
    done = True
    for p in (A, B): p.kill()
    if bad or os.environ.get("LOG"): print("--- MR1\n" + A.log()[-5000:] + "\n--- MR2\n" + B.log()[-5000:])
    for p in (A, B): shutil.rmtree(p.dir)
print("ALL PASS" if not bad else f"{bad} FAILED"); sys.exit(bool(bad))
