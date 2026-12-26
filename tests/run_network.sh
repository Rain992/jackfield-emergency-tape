#!/bin/sh
# Builds a small private network with a PTP master on it, and runs a test from the other side of it.
# Needs root, iproute2, linuxptp, ffmpeg and numpy.   TEST=security_test tests/run_network.sh
cd "$(dirname "$0")/.." || exit 1
ip netns add studio 2>/dev/null && ip link add v0 type veth peer name v1 && ip link set v1 netns studio && ip addr add 10.9.0.1/24 dev v0
ip link set v0 up; ip netns exec studio ip addr add 10.9.0.2/24 dev v1 2>/dev/null; ip netns exec studio ip addr add 10.9.0.66/24 dev v1 2>/dev/null; ip netns exec studio ip link set v1 up; ip netns exec studio ip link set lo up
export OBT_DIR="$(mktemp -d)"
echo '{"schemaVersion":2,"network":{"adapter":"v0"},"access":{"signIn":"network"}}' > "$OBT_DIR/settings.json"
ip netns exec studio ptp4l -i v1 -S -4 -E --logSyncInterval=-3 --logAnnounceInterval=1 --priority1=100 >/tmp/ptp4l.log 2>&1 & P=$!
if [ -n "$1" ]; then "$@" & D=$!; sleep 5; else cargo build -q || exit 1; ./target/debug/jackfield-emergency-tape --engine & D=$!; fi
sleep 1
A=http://localhost:8105/api/v1
export KEY=$(curl -s -X POST -H content-type:application/json -d '{"name":"Test admin","role":"admin"}' $A/keys | python3 -c 'import json,sys;print(json.load(sys.stdin)["key"])')
curl -s $A/settings | python3 -c 'import json,sys;s=json.load(sys.stdin);s["access"].update(network=True,adapter="v0");print(json.dumps(s))' | curl -s -X PUT -d @- $A/settings >/dev/null
sleep 1; ip netns exec studio env -u HTTPS_PROXY -u https_proxy python3 tests/${TEST:-aes67_test}.py; R=$?
kill $P $D; [ -n "$QUIET" ] || tail -40 "$OBT_DIR/events.log"; rm -rf "$OBT_DIR"; exit $R
