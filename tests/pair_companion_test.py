#!/usr/bin/env python3
"""The Companion module with a primary and a secondary. MODULE=<folder with pair-host.mjs and the unpacked module> TEST=tests/pair_companion_test.py tests/run_pair.sh"""
src = open("tests/pair_test.py").read(); exec(src[:src.index("\nA, B = PC(2")])
# The module, running in pair-host.mjs. `now` is what it showed last.
class Companion:
    def __init__(s, config, code):
        s.now = {}; s.p = subprocess.Popen(["node", "pair-host.mjs"], cwd=os.environ["MODULE"], env={**os.environ, "CONFIG": json.dumps(config), "CODE": code}, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True); threading.Thread(target=s.read, daemon=True).start()
    def read(s):
        for l in s.p.stdout:
            if l[0] == "{": s.now = json.loads(l)
    def act(s, n): s.p.stdin.write(f"act {n}\n"); s.p.stdin.flush()
    def v(s, k): return s.now.get("v", {}).get(k)
    def fb(s, k): return s.now.get("fb", {}).get(k)
A, B = PC(2, "MR1"), PC(3, "MR2"); K = None
try:
    c = A.ok("GET", "/settings"); c["stations"][0]["output"]["aes67"].update(enabled=True, address="239.69.8.1", name="t"); c["pair"]["role"] = "primary"; A.ok("PUT", "/settings", c); A.upload(1, "sweep.wav", wav(SWEEP)); time.sleep(1)
    code = A.ok("POST", "/keys", {"name": "Companion", "role": "operator"})["connectionCode"]; cfg = {"host": A.ip, "port": 8106, "station": 1}
    K = Companion(cfg, code); check("works with one PC", wait(lambda: K.v("state") == "READY"), K.now)
    B.ok("POST", "/pair/join", {"address": A.ip, "code": A.ok("POST", "/pair/code")["code"]}); B.key = A.key; time.sleep(4); wait(lambda: B.pair["copied"])
    check("learns where the second one is", wait(lambda: str(K.now["config"].get("second", "")).startswith("10.8.0.3:8106 ")), K.now["config"]); check("shows which is in use", wait(lambda: K.v("in_use") == "Primary" and K.v("second_pc") == "OK"), K.now["v"])
    K.act("start"); check("starts the primary", wait(lambda: A.playing() and K.fb("playing"))); time.sleep(3)
    A.kill(); check("follows to the secondary", wait(lambda: K.v("in_use") == "Secondary" and K.fb("on_secondary") and K.fb("playing") and K.fb("pair_problem")), K.now["v"]); check("contact is not lost", not K.fb("no_contact"))
    saved = K.now["config"]; K.p.stdin.close(); K = Companion(saved, code); check("Companion restarted while the primary is off", wait(lambda: K.v("in_use") == "Secondary"), K.now.get("status"))
    K.act("stop"); check("its buttons work on the secondary", wait(lambda: B.st()["state"] == "stopped")); K.act("start"); wait(B.playing); A.start(); time.sleep(13); check("stays with the one that is playing", K.v("in_use") == "Secondary" and B.playing())
    B.ok("POST", "/pair/hand"); wait(lambda: A.pair["active"] and K.v("in_use") == "Primary"); time.sleep(1); A.kill(); time.sleep(.2); K.act("stop"); check("Stop pressed in the gap still gets through", wait(lambda: B.pair["active"], 6) and wait(lambda: B.st()["state"] == "stopped", 6)); time.sleep(2); check("and stays", B.st()["state"] == "stopped")
    K.act("start"); wait(B.playing); A.start(); wait(lambda: A.pair["other"]["active"]); time.sleep(1)
    A.ok("POST", "/pair/hand"); check("and goes back with it", wait(lambda: K.v("in_use") == "Primary" and K.fb("playing") and K.v("second_pc") == "OK"), K.now["v"])
finally:
    if K: K.p.kill()
    for p in (A, B): p.kill(); shutil.rmtree(p.dir)
print("ALL PASS" if not bad else f"{bad} FAILED"); sys.exit(bool(bad))
