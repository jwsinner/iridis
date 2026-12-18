#!/bin/sh
# Starts one named instance of the fixture on 127.0.0.1.
#   bin/node.sh a                                  # a@127.0.0.1
#   DIST_CONNECT=a@127.0.0.1 bin/node.sh b         # b connects to a at start
#   HIDDEN=1 DIST_CONNECT=a@127.0.0.1 bin/node.sh h   # a hidden peer
# The cookie is random per checkout (tmp/cookie), never committed.
set -eu
cd "$(dirname "$0")/.."
mkdir -p tmp
[ -s tmp/cookie ] || od -An -N16 -tx1 /dev/urandom | tr -d ' \n' > tmp/cookie
exec elixir --name "$1@127.0.0.1" --cookie "$(cat tmp/cookie)" ${HIDDEN:+--hidden} \
  -S mix run --no-halt
