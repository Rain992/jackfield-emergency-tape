#!/usr/bin/env python3
"""Sound card output on Linux with a pretend 44.1 kHz card (PulseAudio). Run: python3 tests/soundcard_test.py [program]"""
import json, os, subprocess, sys, tempfile, time, urllib.request
import numpy as np
W = tempfile.mkdtemp(); os.environ.update(OBT_DIR=W + "/d", XDG_RUNTIME_DIR=W, HOME=W)
os.makedirs(W + "/d/tapes/1")
sh = lambda *a: subprocess.run(a, check=True, stderr=subprocess.DEVNULL)
sh("pulseaudio", "-n", "--exit-idle-time=-1", "--daemonize=yes", "-L", "module-native-protocol-unix", "-L", "module-null-sink sink_name=air rate=44100"); time.sleep(1)
sh("ffmpeg", "-y", "-f", "lavfi", "-i", "sine=frequency=1000:duration=7", "-ac", "2", W + "/d/tapes/1/00000000000000aa.wav")  # found and taken in at the start
json.dump({"schemaVersion": 2, "access": {"signIn": "network"}, "stations": [{"id": 1, "play": {"autoStart": True}, "output": {"card": {"enabled": True, "device": "pulse", "bufferMs": 60}}}]}, open(W + "/d/settings.json", "w"))
P = subprocess.Popen([sys.argv[1] if len(sys.argv) > 1 else "target/debug/jackfield-emergency-tape", "--engine"], stderr=subprocess.DEVNULL)
st = lambda: json.load(urllib.request.urlopen("http://localhost:8105/api/v1/stations/1/status"))
time.sleep(2)
# Wait until it plays, and then listen to the pretend card
for _ in range(40):
    if st()["ready"]: break
    time.sleep(.25)
time.sleep(float(os.environ.get("SETTLE", 150))); R = subprocess.Popen(["parec", "-d", "air.monitor", "--rate=44100", "--format=float32le", "--channels=2", "--file-format=wav", W + "/out.wav"]); time.sleep(20); R.terminate(); R.wait(); s = st(); P.kill()
b = open(W + "/out.wav", "rb").read(); x = np.frombuffer(b[b.index(b"data") + 8:][:-((len(b) - b.index(b"data")) % 8) or None], "<f4")[::2][8820:-8820]
k = 441; y = x[:len(x) // k * k].reshape(-1, k); lev = 20 * np.log10(np.sqrt((y**2).mean(1)) + 1e-9)
F = np.abs(np.fft.rfft(x[:441000] * np.hanning(441000))); hz = F.argmax() / 10
print("ready", s["ready"], "problems", s["problems"], f"{len(x)/44100:.1f} s recorded, {hz} Hz, level {lev.min():.2f} to {lev.max():.2f} dB")
good = s["ready"] and abs(hz - 1000) < .5 and lev.max() - lev.min() < 1.5; print("PASS" if good else "FAIL", "steady tone from the card, including where the 7 second tape goes round")
subprocess.run(["pulseaudio", "-k"]); sys.exit(not good)
