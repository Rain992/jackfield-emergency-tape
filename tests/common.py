"""Shared by the network tests: talks to the player over HTTPS from the pretend studio network."""
import base64, http.client, json, os, ssl
# The player's address on the pretend network, and an admin key, both made by run_network.sh
IP, KEY = "10.9.0.1", os.environ["KEY"]
TLS = ssl._create_unverified_context()
# One request. Gives back the status, the text and the headers. `src` is the address it comes from, and headers are
# written with _ for -, such as X_Api_Key.
def req(method, path, body=None, src="10.9.0.2", **h):
    c = http.client.HTTPSConnection(IP, 8106, timeout=20, context=TLS, source_address=(src, 0))
    h = {k.replace("_", "-"): str(v) for k, v in h.items()}
    if isinstance(body, dict): body = json.dumps(body); h["Content-Type"] = "application/json"
    p = path[1:] if path.startswith("//") else path if path.startswith("/api/") else "/api/v1" + path
    try: c.request(method, p, body, h)
    except (BrokenPipeError, ConnectionResetError, ssl.SSLError):
        if not body: raise
        return 413, "hung up on", {}  # refused before all of it was sent
    r = c.getresponse(); t = r.read().decode("utf8", "replace")
    return r.status, t, {k.lower(): v for k, v in r.getheaders()}
# The header with a key
def K(k=KEY): return {"X_Api_Key": k}
# A request that must work
def ok(method, path, body=None, k=KEY):
    s, t, _ = req(method, path, body, **K(k)); assert s < 300, (method, path, s, t)
    try: return json.loads(t)
    except ValueError: return t
# Makes a key and gives it back
def make(name, role, stations=()): return ok("POST", "/keys", {"name": name, "role": role, "stations": list(stations)})["key"]
# The two steps of a tus upload: make it, and send a piece
def create(station, name, length, k=KEY): return req("POST", f"/stations/{station}/uploads", Tus_Resumable="1.0.0", Upload_Length=length, Upload_Metadata="filename " + base64.b64encode(name.encode()).decode(), **K(k))
def patch(u, at, b, k=KEY): return req("PATCH", u, b, Tus_Resumable="1.0.0", Upload_Offset=at, Content_Type="application/offset+octet-stream", **K(k))
# Uploads a whole file, waits for its check, and gives back its number
def upload(station, name, data):
    import time
    s, t, h = create(station, name, len(data)); assert s == 201, t
    u = h["location"]
    for i in range(0, len(data), 1 << 20): assert patch(u, i, data[i:i + (1 << 20)])[0] == 204
    i = u.split("/")[-1]
    while (t := next(t for t in ok("GET", f"/stations/{station}/tapes")["tapes"] if t["id"] == i))["state"] == "checking": time.sleep(.2)
    assert t["state"] == "ready", t
    return i
