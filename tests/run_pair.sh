#!/bin/sh
# Three pretend PCs on one switch: a primary, a secondary, and the studio, which records and is the PTP master.
# Needs root, iproute2, linuxptp and numpy.   sudo tests/run_pair.sh
cd "$(dirname "$0")/.." || exit 1
cargo build -q || exit 1
ip link add jet0 type bridge mcast_snooping 0 && ip link set jet0 up && ip link add jets type veth peer name jetv1 && ip link set jetv1 master jet0 up && ip addr add 10.8.0.1/24 dev jets && ip link set jets up
for n in 2 3; do
  ip netns add jet$n && ip link add jetv$n type veth peer name net0 netns jet$n && ip link set jetv$n master jet0 up
  ip netns exec jet$n ip addr add 10.8.0.$n/24 dev net0; ip netns exec jet$n ip link set net0 up; ip netns exec jet$n ip link set lo up
done
# A second network for the data, so that a player can have audio on one card and everything else on another.
ip link add jetd type bridge && ip addr add 10.9.8.1/24 dev jetd && ip link set jetd up
for n in 2 3; do
  ip link add jetw$n type veth peer name net1 netns jet$n && ip link set jetw$n master jetd up
  ip netns exec jet$n ip addr add 10.9.8.$n/24 dev net1; ip netns exec jet$n ip link set net1 up
done
ptp4l -i jets -S -4 -E --logSyncInterval=-3 --logAnnounceInterval=1 --priority1=100 >/tmp/ptp4l-pair.log 2>&1 & P=$!
env -u HTTPS_PROXY -u https_proxy python3 "${TEST:-tests/pair_test.py}"; R=$?
kill $P; ip netns del jet2; ip netns del jet3; ip link del jets; ip link del jet0; ip link del jetd
exit $R
