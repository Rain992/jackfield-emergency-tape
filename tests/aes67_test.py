#!/usr/bin/env python3
"""Records several stations' AES67 streams on another machine and checks every sample. Run tests/run_network.sh"""
import io, math, os, socket, struct, subprocess, sys, threading, time, wave
import numpy as np
from common import *
N = int(os.environ.get("MANY", 6)); ME = "10.9.0.2"; stop = threading.Event(); rec = [[] for _ in range(N)]
def check(n, good, info=""):
    print(("PASS " if good else "FAIL ") + n, info, flush=True); check.bad |= not good
check.bad = False
# Joins one station's stream and keeps every packet with the time it came
def recorder(n):
    a = f"239.69.1.{n+1}"; s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20); s.bind((a, 5004))
    s.setsockopt(socket.IPPROTO_IP, socket.IP_ADD_MEMBERSHIP, socket.inet_aton(a) + socket.inet_aton(ME)); s.settimeout(.5)
    while not stop.is_set():
        try: b = s.recv(2000)
        except socket.timeout: continue
        rec[n].append((time.time(), b))
# Turns recorded packets into numbers from -1 to 1, left and right. Each packet has a 12-byte RTP heading, and then
# 24-bit samples.
def audio(n, frm=0, to=None):
    a = np.frombuffer(b"".join(p[12:] for _, p in rec[n][frm:to]), np.uint8).reshape(-1, 6)
    f = lambda c: ((a[:, c].astype(np.int32) << 24 | a[:, c+1].astype(np.int32) << 16 | a[:, c+2].astype(np.int32) << 8) >> 8) / 8388608
    return f(0), f(3)
# Makes a WAV file from numbers
def wav(x, rate=48000):
    b = io.BytesIO(); w = wave.open(b, "wb"); w.setnchannels(2); w.setsampwidth(2); w.setframerate(rate); w.writeframes((np.stack(x, 1) * 32767).round().astype("<i2").tobytes()); w.close(); return b.getvalue()
# N stations, each with its own stream. Number 6 has loudness on, and the rest play the file exactly.
s = ok("GET", "/settings"); one = s["stations"][0]; s["stations"] = []
for n in range(N):
    d = json.loads(json.dumps(one)); d.update(id=n + 1, name=f"Station {n+1}"); d["play"].update(normalise=n == 5, autoStart=True); d["output"]["aes67"].update(enabled=True, address=f"239.69.1.{n+1}", name=f"Tape {n+1}"); s["stations"].append(d)
ok("PUT", "/settings", s)
for n in range(N): threading.Thread(target=recorder, args=(n,), daemon=True).start()
time.sleep(1); m = len(rec[0]); check("silent streams are there before anything plays", m > 900 and np.abs(audio(0)[0]).max() == 0, m)
# Station 1: a known noise, so every sample can be compared. 7.0 s and 3.3 s tapes, to test the join.
r = np.random.default_rng(1); noise = r.uniform(-.5, .5, (2, 48000 * 7)); noise2 = r.uniform(-.5, .5, (2, 158400))
a = upload(1, "a.wav", wav(noise)); b = upload(1, "b.wav", wav(noise2)); ok("PUT", "/stations/1/playlist", {"items": [a, b]})
for n in range(1, N): t = np.arange(48000) / 48000; x = .3 * np.sin(2 * np.pi * (300 + 100 * n) * t); upload(n + 1, f"tone{n}.wav", wav([x, x]))
# Wait for the clock, then start again from the top and record 25 seconds
while not ok("GET", "/status")["clock"]["locked"]: time.sleep(.5)
time.sleep(3); mark = [len(x) for x in rec]; ok("POST", "/stations/1/actions/restart"); time.sleep(25); end = [len(x) for x in rec]
st = ok("GET", "/status"); check("locked to the PTP master", st["clock"]["locked"], f'{st["clock"]["offsetUs"]:.0f} us')
L, R = audio(0, mark[0], end[0]); want = np.concatenate([noise, noise2] * 4, 1); want = (want * 32767).round() / 32768
# Find where the recording starts in the known noise, and compare everything from there
seg = want[0][2000:50000]; f = np.fft.irfft(np.fft.rfft(L, 2**22) * np.conj(np.fft.rfft(seg, 2**22)))[:48000 * 9]; at = int(f.argmax()) - 2000
n = min(len(L) - at, want.shape[1]); e = max(np.abs(L[at+1000:at+n] - want[0][1000:n]).max(), np.abs(R[at+1000:at+n] - want[1][1000:n]).max())
check("every sample is the file's own, through joins and going round", e < 1.5 / 8388608, f"{n/48000:.1f} s compared, worst {e:.1e}, started {at/48:.0f} ms after the command")
for n in range(N):
    # The packet numbers must go up by 1, and the times by 48 samples (1 ms)
    p = [b for _, b in rec[n][mark[n]:end[n]]]; q = [struct.unpack(">H", x[2:4])[0] for x in p]; t = [struct.unpack(">I", x[4:8])[0] for x in p]
    if not (all((b-a) % 65536 == 1 for a, b in zip(q, q[1:])) and all((b-a) % 2**32 == 48 for a, b in zip(t, t[1:]))): check(f"stream {n+1} is unbroken", False)
check("no packet missing or out of time on any station", not check.bad, f"{sum(end)-sum(mark)} packets")
# The time in each packet against the time it came. Both PCs are this one, so their clocks are the same.
late = np.concatenate([[((t*48000) - struct.unpack(">I", p[4:8])[0] + 2**31) % 2**32 - 2**31 for t, p in rec[n][mark[n]:end[n]]] for n in range(N)]) / 48
check("packets leave on time by the master's clock", .5 < np.median(late) < 2.5, f"median {np.median(late):.2f} ms, 99.9% under {np.percentile(late, 99.9):.2f} ms")
for n in range(1, N):
    # Each station plays its own tone: look for any trace of another one
    x = audio(n, end[n] - 2000, end[n])[0]; F = np.abs(np.fft.rfft(x * np.hanning(len(x)))); hz = F.argmax() / 2; top = F.max(); F[max(0, F.argmax()-20):F.argmax()+21] = 0
    if abs(hz - 300 - 100 * n) > 1 or 20*np.log10(F.max()/top) > -80: check(f"station {n+1} plays only its own tape", False, f"{hz} Hz, next {20*np.log10(F.max()/top):.0f} dB")
check("no station hears another", not check.bad)
if N > 5:
    x = audio(5, end[5] - 2000, end[5])[0]; check("loudness is brought to -23 LUFS", abs(20*np.log10(np.abs(x).max()) + 23 + 0.0) < .7, f"{20*np.log10(np.abs(x).max()):.1f} dBFS peak for a stereo tone")
# How the streams are described and announced
sdp = ok("GET", "/stations/1/sdp"); check("our SDP names the PTP clock", "ts-refclk:ptp=IEEE1588-2008" in sdp and "L24/48000/2" in sdp)
check("our streams are announced (SAP)", sum(f["ours"] for f in ok("GET", "/streams")) == N)
check("processor", True, f'{st["cpu"]["program"]}% of this PC for {N} stations')
stop.set(); sys.exit(check.bad)
