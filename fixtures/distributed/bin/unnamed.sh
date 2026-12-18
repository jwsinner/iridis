#!/bin/sh
# An unnamed instance (no distribution): must stay fully usable.
set -eu
cd "$(dirname "$0")/.."
exec iex -S mix
