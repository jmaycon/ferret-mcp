#!/bin/bash
# Every check, with a Postgres that exists only for this run. PG_BIN: the folder with initdb and postgres.
set -euo pipefail
cd "$(dirname "$0")/.."
PG_BIN=${PG_BIN:-$(ls -d /usr/lib/postgresql/*/bin 2>/dev/null | sort -V | tail -1)}
[[ -x ${PG_BIN:-}/initdb ]] || { echo 'Set PG_BIN to the folder with initdb and postgres.' >&2; exit 2; }
work=$(mktemp -d)
stop() { [[ -z ${server:-} ]] || { kill -INT "$server"; wait "$server" || :; }; rm -rf -- "${work:?}"; }
trap stop EXIT
"$PG_BIN/initdb" -D "$work/data" -U ferret -A trust --no-sync --locale=C -E UTF8 > "$work/log"
"$PG_BIN/postgres" -D "$work/data" -k "$work" -c listen_addresses= -c fsync=off >> "$work/log" 2>&1 &
server=$!
for _ in $(seq 100); do [[ ! -S $work/.s.PGSQL.5432 ]] || break; sleep 0.1; done
export FERRET_TEST_DATABASE="host=$work user=ferret dbname=postgres"
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
