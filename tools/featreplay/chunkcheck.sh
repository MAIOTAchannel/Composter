#!/bin/bash
# chunkcheck.sh <world> <seed> <cx> <cz> [y0,y1]
# Dumps every top-level feature of the chunk's decoration (level 2), replays each one on the
# official server code and prints OK / DIFF per feature. Run from the repository root after
# `cargo build --release -p composter-worldgen --example treediag`.
# Environment: JAVA (java binary, default java), CP (classpath: server jar + libraries),
# OUT (dump directory, default target/featreplay).
set -e
# (Git Bash on Windows: `pwd -W` gives a path java understands inside the ;-separated classpath)
H=$(cd "$(dirname "$0")" && (pwd -W 2>/dev/null || pwd))
JAVA=${JAVA:-java}
OUT=${OUT:-target/featreplay}
D=$OUT/$2_$3_$4; rm -rf "$D"; mkdir -p "$D"
[ -f "$H/FeatReplay.class" ] || javac -cp "$CP" -d "$H" "$H/FeatReplay.java"
COMPOSTER_DUMP_Y=${5:-40,140} COMPOSTER_DUMP_PLACED="*@$3,$4" COMPOSTER_DUMP_FILE="$D/{}.txt" \
  target/release/examples/treediag "$1" "$2" "$3" "$4" > /dev/null 2>&1
"$JAVA" -cp "$CP;$H" FeatReplay batch "$2" "$D"/*.txt > /dev/null 2>&1 || true
for f in "$D"/*.txt; do
  r=$(python -I "$H/fdiff.py" "$f" "$f.vanilla" 2>&1 | head -2 | tr '\n' ' ')
  case "$r" in *identical*) echo "OK   $(basename "$f" .txt)";; *) echo "DIFF $(basename "$f" .txt): $r";; esac
done
