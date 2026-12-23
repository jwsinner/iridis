#!/bin/sh
# O-01 console-output corpus: captures real Elixir/Phoenix console output for one toolchain.
#
# Usage:
#   crates/ide-output/tests/corpus/capture.sh <1.19.7|1.20.5> [scenario ...]
#
#   scenarios (default: all, in this order): request_error genserver_crash
#   supervisor_reports compile_cascade compile_errors compile_warnings recompile_warnings ecto_n1
#   test_failure log_flood_sample
#
#   The label picks the toolchain under ~/.local/iridis-toolchains:
#     1.19.7 -> elixir-1.19.7-otp-28 + otp-28.5.0.10
#     1.20.5 -> elixir-1.20.5-otp-29 + otp-29.2
#   Override with ELIXIR_BIN=... OTP_BIN=... (any other label then works too).
#
# Writes crates/ide-output/tests/corpus/elixir-<label>/<scenario>.log: the bytes the
# program wrote to stdout and stderr, merged in arrival order through one pipe (2>&1 |
# cat, not a TTY), then redacted (below). Nothing else is changed: no reflow, no ANSI
# stripping. The O01CANARY-* strings are seeded on purpose (masking-test canaries).
#
# Needs: sh, awk, sed, curl, docker with the image postgres:17 already pulled (only the
# ecto_n1 scenario; the container is named o01-pg-*, gets a random host port and is
# removed at the end), the local Hex cache (~/.hex/packages/hexpm with phoenix, plug,
# bandit, ecto, ...) and an already-fetched copy of ecto_sql, postgrex and db_connection
# (O01_DB_DEPS, default: the phoenix-with-deps fixture's deps/ in the scratchpad, whose
# mix.lock supplies the lock entries; it is only read).
#
# It never contacts hex.pm: HEX_OFFLINE=1 is exported, Hex packages come from the local
# cache and the database deps are copied into the scratch project's deps/.
#
# Work happens in $O01_SCRATCH/o01-corpus-<label>/shop, a copy of fixtures/phoenix (no
# _build, no deps) plus overlay/base (whole files; config.exs, dev.exs, mix.exs and
# mix.lock are patched with awk/cat below); overlay/warnings and overlay/reload are copied
# in only for compile_warnings and recompile_warnings. The esbuild/tailwind watchers are
# removed from its config/dev.exs (they need the network). The whole o01-corpus-<label>
# directory is deleted at the end unless O01_KEEP=1.
#
# Redaction (sed, on the saved files only): the scratch work dir -> /w (so the project is
# /w/shop), $HOME -> ~, the host name -> host, the user name -> user.

set -eu

LABEL=${1:?usage: capture.sh <1.19.7|1.20.5> [scenario ...]}
shift
TC=$HOME/.local/iridis-toolchains
case $LABEL in
1.19.7)
  : "${ELIXIR_BIN:=$TC/elixir-1.19.7-otp-28/bin}" "${OTP_BIN:=$TC/otp-28.5.0.10/bin}" ;;
1.20.5)
  : "${ELIXIR_BIN:=$TC/elixir-1.20.5-otp-29/bin}" "${OTP_BIN:=$TC/otp-29.2/bin}" ;;
*)
  : "${ELIXIR_BIN:?set ELIXIR_BIN for label $LABEL}" "${OTP_BIN:?set OTP_BIN for label $LABEL}" ;;
esac

HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../../../.." && pwd)
SCRATCH=${O01_SCRATCH:-/tmp/claude-1000/s/780932467881/scratchpad}
DB_DEPS=${O01_DB_DEPS:-$SCRATCH/fixtures/phoenix-with-deps/deps}
WORK=$SCRATCH/o01-corpus-$LABEL
PROJ=$WORK/shop
OUT=$HERE/elixir-$LABEL
PG=o01-pg-$LABEL-$$
PIDFILE=$WORK/server.pid

export PATH="$ELIXIR_BIN:$OTP_BIN:$PATH" HEX_OFFLINE=1 MIX_ENV=dev
unset O01_DB O01_SASL O01_PG_PORT

say() { printf '>> %s\n' "$*" >&2; }

cleanup() {
  stop_server 2>/dev/null || true
  docker rm -f "$PG" >/dev/null 2>&1 || true
}
trap cleanup EXIT INT TERM

# --- helpers --------------------------------------------------------------------------

free_port() {
  erl -noshell -eval \
    '{ok,S}=gen_tcp:listen(0,[{ip,{127,0,0,1}}]),{ok,P}=inet:port(S),io:format("~b~n",[P]),halt().'
}

# Escapes a string for use as a sed regex with | as the delimiter.
esc() { printf '%s' "$1" | sed 's/[][\.*^$|/]/\\&/g'; }

# redact RAW DEST
redact() {
  sed -e "s|$(esc "$WORK")|/w|g" \
    -e "s|$(esc "$HOME")|~|g" \
    -e "s|$(esc "$(hostname)")|host|g" \
    -e "s|$(esc "$(id -un)")|user|g" "$1" >"$2"
  rm -f "$1"
  say "wrote $2 ($(wc -l <"$2") lines)"
}

# capture NAME CMD... : runs CMD in the project, stdout+stderr through one pipe.
capture() {
  name=$1
  shift
  (cd "$PROJ" && "$@" </dev/null 2>&1 | cat >"$WORK/$name.raw") || true
  redact "$WORK/$name.raw" "$OUT/$name.log"
}

# start_server NAME : mix phx.server in the background, output to $WORK/NAME.raw.
start_server() {
  PORT=$(free_port)
  export PORT
  rm -f "$PIDFILE"
  (cd "$PROJ" && sh -c 'echo $$ >"$0"; exec mix phx.server' "$PIDFILE" </dev/null 2>&1 |
    cat >"$WORK/$1.raw") &
  SERVER_PIPE=$!
  i=0
  until grep -q "Running ShopWeb.Endpoint" "$WORK/$1.raw" 2>/dev/null; do
    i=$((i + 1))
    [ $i -lt 600 ] || { say "server did not start"; cat "$WORK/$1.raw" >&2; exit 1; }
    sleep 0.1
  done
  sleep 0.5
}

stop_server() {
  [ -f "$PIDFILE" ] || return 0
  kill -TERM "$(cat "$PIDFILE")" 2>/dev/null || true
  wait "$SERVER_PIPE" 2>/dev/null || true
  rm -f "$PIDFILE"
}

# req CURL-ARGS... PATH : one request; the status goes to stderr (not into the log).
req() {
  last=
  for a in "$@"; do last=$a; done
  code=$(curl -s -o /dev/null -w '%{http_code}' -b "$WORK/jar" -c "$WORK/jar" "$@" || true)
  say "  $code $last"
  sleep 0.4
}

url() { printf 'http://127.0.0.1:%s%s' "$PORT" "$1"; }

# awk_edit FILE PROGRAM : rewrites FILE through awk.
awk_edit() {
  awk "$2" "$1" >"$1.o01tmp"
  mv "$1.o01tmp" "$1"
}

# --- the scratch project --------------------------------------------------------------

prepare() {
  say "preparing $PROJ with $(elixir --short-version 2>/dev/null || elixir --version | tail -1)"
  rm -rf "$WORK"
  mkdir -p "$PROJ" "$OUT"
  (cd "$REPO/fixtures/phoenix" && tar cf - --exclude=./_build --exclude=./deps .) |
    (cd "$PROJ" && tar xf -)
  cp -R "$HERE/overlay/base/." "$PROJ/"

  # No watchers (same edit as crates/ide-runtime/tests/live_elixir.rs `shop()`), plus the
  # repo config and the SASL switch.
  awk_edit "$PROJ/config/dev.exs" '
    /^  watchers: \[/ { print "  watchers: [],"; skip = 1; next }
    skip && /^  \],/ { skip = 0; next }
    !skip { print }'
  cat >>"$PROJ/config/dev.exs" <<'EOF'

# O-01 corpus overlay.
config :shop, Shop.Repo,
  username: "postgres",
  password: System.get_env("O01_PG_PASSWORD", "postgres"),
  hostname: "localhost",
  port: String.to_integer(System.get_env("O01_PG_PORT", "5432")),
  database: "shop_dev",
  stacktrace: true,
  show_sensitive_data_on_connection_error: true,
  pool_size: 5

config :logger, handle_sasl_reports: System.get_env("O01_SASL") == "1"
EOF
  # Phoenix's generator default: request_id in the console metadata.
  awk_edit "$PROJ/config/config.exs" '
    /^import_config/ {
      print "config :logger, :default_formatter, metadata: [:request_id]"
      print "config :shop, ecto_repos: [Shop.Repo]"
      print ""
    }
    { print }'
  awk_edit "$PROJ/mix.exs" '
    { print }
    /\{:jason, "~> 1.2"\},/ {
      print "      {:ecto_sql, \"~> 3.13\"},"
      print "      {:postgrex, \">= 0.0.0\"},"
    }'
  grep -E '^  "(ecto_sql|postgrex|db_connection)":' "$DB_DEPS/../mix.lock" >"$WORK/lock.add"
  awk -v add="$WORK/lock.add" '
    { print }
    NR == 1 { while ((getline l < add) > 0) print l }' "$PROJ/mix.lock" >"$PROJ/mix.lock.o01tmp"
  mv "$PROJ/mix.lock.o01tmp" "$PROJ/mix.lock"
  mkdir -p "$PROJ/deps"
  for d in ecto_sql postgrex db_connection; do cp -R "$DB_DEPS/$d" "$PROJ/deps/$d"; done

  (cd "$PROJ" && mix deps.get && mix compile && MIX_ENV=test mix compile) \
    >"$WORK/prepare.log" 2>&1 || { cat "$WORK/prepare.log" >&2; exit 1; }
}

# --- scenarios --------------------------------------------------------------------------

request_error() {
  start_server request_error
  req -H 'accept: text/html' "$(url /)"
  req "$(url /api/products)"
  # A browser-shaped form POST: fetch the form (and its CSRF token) first.
  page=$(curl -s -b "$WORK/jar" -c "$WORK/jar" "$(url /products/new)")
  sleep 0.4
  token=$(printf '%s' "$page" | sed -n 's/.*name="_csrf_token"[^>]*value="\([^"]*\)".*/\1/p' | head -1)
  # Without the token first (a 403 with Plug's debug-level exception entry), then with it.
  req --data-urlencode "product[name]=Desk lamp" --data-urlencode "password=O01CANARY-param-5d1e" \
    "$(url /products)"
  req --data-urlencode "_csrf_token=$token" --data-urlencode "product[name]=Desk lamp" \
    --data-urlencode "product[price_cents]=3500" --data-urlencode "password=O01CANARY-param-5d1e" \
    "$(url /products)"
  # Phoenix filters "password" ([FILTERED]); "api_key" is not in its default filter list,
  # so this canary reaches the console as is.
  req --data-urlencode "email=alice@example.com" --data-urlencode "password=O01CANARY-param-5d1e" \
    --data-urlencode "api_key=O01CANARY-param-5d1e" "$(url /api/sessions)"
  req "$(url /api/orders/1001/checkout)"
  req "$(url /api/orders/1002/checkout)"
  req -H 'accept: text/html' "$(url /products)"
  sleep 0.5
  stop_server
  redact "$WORK/request_error.raw" "$OUT/request_error.log"
}

cart_crashes() {
  start_server "$1"
  req "$(url /api/cart)"
  req "$(url /api/cart/crash/coupon)"
  sleep 1
  req "$(url /api/cart/crash/remove)"
  sleep 1
  req "$(url /api/cart/crash/quantity)"
  sleep 1
  req "$(url /api/cart)"
  sleep 0.5
  stop_server
  redact "$WORK/$1.raw" "$OUT/$1.log"
}

genserver_crash() { cart_crashes genserver_crash; }

supervisor_reports() {
  O01_SASL=1
  export O01_SASL
  cart_crashes supervisor_reports
  unset O01_SASL
  # Keep the file small: the first 30 lines of the ~2,400 boot progress reports, then from
  # the endpoint's "Running ShopWeb.Endpoint" line on (the crashes and their reports).
  f=$OUT/supervisor_reports.log
  run=$(grep -n 'Running ShopWeb.Endpoint' "$f" | head -1 | cut -d: -f1)
  { sed -n 1,30p "$f"; sed -n "$run,\$p" "$f"; } > "$f.trim" && mv "$f.trim" "$f"
}

compile_cascade() {
  f=$PROJ/lib/shop/catalog.ex
  cp "$f" "$WORK/catalog.ex.orig"
  # Delete the `end` of `def list_products do` (mid-file; the product controller and the
  # LiveView call Shop.Catalog). A syntax error stops the parallel compiler at that file.
  awk_edit "$f" '
    /def list_products do/ { armed = 1 }
    armed && /^  end$/ { armed = 0; next }
    { print }'
  capture compile_cascade mix compile
  cp "$WORK/catalog.ex.orig" "$f"
  (cd "$PROJ" && mix compile >/dev/null 2>&1)
}

compile_errors() {
  f=$PROJ/lib/shop/catalog.ex
  cp "$f" "$WORK/catalog.ex.orig"
  # Three undefined variables in one module: several `error:` diagnostics, then the
  # CompileError for the module.
  sed -e 's/Enum.sort_by(& &1.name)/Enum.sort_by(\& \&1.name, sort_order)/' \
    -e 's/&Map.get(&1, id))/\&Map.get(\&1, product_id))/' \
    -e 's/Phoenix.PubSub.broadcast(Shop.PubSub, @topic/Phoenix.PubSub.broadcast(Shop.PubSub, topic/' \
    "$WORK/catalog.ex.orig" >"$f"
  capture compile_errors mix compile
  cp "$WORK/catalog.ex.orig" "$f"
  (cd "$PROJ" && mix compile >/dev/null 2>&1)
}

compile_warnings() {
  cp -R "$HERE/overlay/warnings/." "$PROJ/"
  capture compile_warnings mix compile --force
  rm -f "$PROJ/lib/shop/reports.ex" "$PROJ/lib/shop_web/controllers/report_controller.ex"
  (cd "$PROJ" && mix compile >/dev/null 2>&1)
}

recompile_warnings() {
  g=$PROJ/lib/shop/greeting.ex
  cp "$HERE/overlay/reload/lib/shop/greeting.ex" "$g"
  (cd "$PROJ" && mix compile >/dev/null 2>&1)
  start_server recompile_warnings
  req "$(url /api/products)"
  for n in 1 2; do
    # An edit the compiler sees (a bare `touch` keeps the digest, so Mix skips it).
    printf '# edit %s\n' "$n" >>"$g"
    sleep 1.1
    req "$(url /api/products)"
  done
  cp "$g" "$WORK/greeting.ex.ok"
  awk_edit "$g" '{ l[NR] = $0 } END { for (i = 1; i <= NR; i++) if (l[i] != "end") print l[i] }'
  sleep 1.1
  req "$(url /api/products)"
  cp "$WORK/greeting.ex.ok" "$g"
  printf '# fixed\n' >>"$g"
  sleep 1.1
  req "$(url /api/products)"
  sleep 0.5
  stop_server
  rm -f "$g"
  (cd "$PROJ" && mix compile >/dev/null 2>&1)
  redact "$WORK/recompile_warnings.raw" "$OUT/recompile_warnings.log"
}

ecto_n1() {
  docker run -d --name "$PG" -e POSTGRES_PASSWORD=o01-local -p 127.0.0.1::5432 postgres:17 >/dev/null
  O01_PG_PORT=$(docker port "$PG" 5432/tcp | head -1 | sed 's/.*://')
  O01_PG_PASSWORD=o01-local
  O01_DB=1
  export O01_PG_PORT O01_PG_PASSWORD O01_DB
  i=0
  until docker exec "$PG" pg_isready -U postgres -h 127.0.0.1 >/dev/null 2>&1; do
    i=$((i + 1))
    [ $i -lt 120 ] || { say "postgres did not start"; exit 1; }
    sleep 0.5
  done
  sleep 1
  (cd "$PROJ" && mix ecto.create && mix ecto.migrate && mix run priv/repo/seeds.exs) \
    >"$WORK/ecto_setup.log" 2>&1 || { cat "$WORK/ecto_setup.log" >&2; exit 1; }
  start_server ecto_n1
  req "$(url /api/store/n1)"
  req "$(url /api/store/preload)"
  req "$(url /api/store/join)"
  sleep 0.5
  stop_server
  unset O01_DB O01_PG_PORT O01_PG_PASSWORD
  docker rm -f "$PG" >/dev/null
  redact "$WORK/ecto_n1.raw" "$OUT/ecto_n1.log"
}

test_failure() {
  capture test_failure env MIX_ENV=test mix test --seed 0
}

log_flood_sample() {
  capture log_flood_sample mix run -e 'Shop.Flood.run(4, 3500)'
}

# --- main ---------------------------------------------------------------------------------

[ $# -gt 0 ] || set -- request_error genserver_crash supervisor_reports compile_cascade \
  compile_errors compile_warnings recompile_warnings ecto_n1 test_failure log_flood_sample
prepare
for s in "$@"; do
  say "$s"
  "$s"
done
if [ "${O01_KEEP:-0}" != 1 ]; then rm -rf "$WORK"; fi
