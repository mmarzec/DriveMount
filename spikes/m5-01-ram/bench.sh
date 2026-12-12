#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Spike M5-01: mounts a RAM disk on Q: in one process and runs `bench` against it from another
# (a process that reads its own drive cannot be killed cleanly: see the report).
#   ./bench.sh "<mount options>" "<bench options>"
exe=${EXE:-target/b/release/m5-01-ram.exe}
work=$(mktemp -d)
marker=$(cygpath -w "$work/stop")
$exe mount Q: --until "$marker" $1 > "$work/out" 2>&1 &
pid=$!
for _ in $(seq 50); do grep -q mounted "$work/out" 2>/dev/null && break; sleep 0.1; done
grep mounted "$work/out"
$exe bench --path 'Q:\' $2 | grep -v elevated
touch "$work/stop"
wait $pid
grep -E "private|unmounted" "$work/out"
rm -rf "$work"
