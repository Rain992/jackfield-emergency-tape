#!/usr/bin/env python3
"""Primary and secondary with audio on one network card and data on another. TEST=tests/pair_two_networks_test.py tests/run_pair.sh"""
src = open("tests/pair_test.py").read().replace('adapter="net0"', 'adapter="net1"').replace('f"10.8.0.{n}"', 'f"10.9.8.{n}"'); exec(src[:src.index("\nA, B = PC(2")])
# Pulls a PC's cable, or puts it back. jetv is the audio network and jetw the data network.
link = lambda n, up: subprocess.run(["ip", "link", "set", n, "up" if up else "down"])
A, B = PC(2, "MR1"), PC(3, "MR2"); threading.Thread(target=recorder, daemon=True).start(); a, b = "10.8.0.2", "10.8.0.3"
try:
    c = A.ok("GET", "/settings"); c["stations"][0]["output"]["aes67"].update(enabled=True, address="239.69.8.1", name="t"); c["pair"]["role"] = "primary"; A.ok("PUT", "/settings", c); A.upload(1, "sweep.wav", wav(SWEEP)); time.sleep(1)
    B.ok("POST", "/pair/join", {"address": A.ip, "code": A.ok("POST", "/pair/code")["code"]}); time.sleep(3); B.key = A.key; check("paired over the data network", wait(lambda: B.pair["copied"])); check("equipment is given the data address", A.st()["pair"]["otherAddress"] == "10.9.8.3:8106")
    A.ok("POST", "/stations/1/actions/start"); wait(A.playing); time.sleep(10); check("audio is on the audio network", senders(time.time() - 2) == {a}, senders(time.time() - 2))
    t = time.time(); before = where(t - 1); link("jetv2", False); check("only the primary's audio cable is pulled: it hands over by itself", wait(lambda: B.pair["active"] and not A.pair["active"], 10), f"{time.time() - t:.1f} s"); time.sleep(4); g, _ = gap(t - 2); check("the gap is short", g < 2.5, f"{g:.2f} s"); now = time.time() - 1; off = where(now) - (before + now - (t - 1)); check("from the same place", abs(off) < 1, f"{off:+.2f} s"); check("and says why", "audio network" in B.pair["took"]["why"] and not B.pair["took"]["asked"], B.pair["took"])
    t = time.time(); link("jetv2", True); time.sleep(12); check("it does not go back in the middle", senders(t) == {b} and B.pair["active"], senders(t)); A.ok("POST", "/pair/hand"); check("Hand back", wait(lambda: A.pair["active"])); time.sleep(3)
    t = time.time(); link("jetw2", False); time.sleep(5); check("only the data cable is pulled: the secondary hears the stream and stays quiet", senders(t) == {a}, senders(t)); link("jetw2", True); check("and all is well again", wait(lambda: not B.pair["problem"] and not B.pair["active"], 15)); g, both = gap(t); check("nobody listening noticed", g < .1 and both == 0, f"gap {g:.2f} s")
    A.ok("POST", "/pair/hand"); check("Hand over", wait(lambda: B.pair["active"])); time.sleep(3); check("the secondary is sending", senders(time.time() - 1) == {b}, senders(time.time() - 1)); t = time.time(); link("jetv3", False); check("the secondary's audio cable is pulled while it plays: the primary has it back", wait(lambda: A.pair["active"] and not B.pair["active"], 10)); time.sleep(3); g, _ = gap(t - 2); check("the gap is short", g < 2.5, f"{g:.2f} s"); link("jetv3", True)
finally:
    done = True
    for p in (A, B): p.kill()
    if bad or os.environ.get("LOG"): print("--- MR1\n" + A.log()[-4000:] + "\n--- MR2\n" + B.log()[-4000:])
    for p in (A, B): shutil.rmtree(p.dir)
print("ALL PASS" if not bad else f"{bad} FAILED"); sys.exit(bool(bad))
