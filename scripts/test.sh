#!/bin/bash
# Every check, with a Postgres that exists only for this run.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/tools.sh
get_postgres
bash scripts/test-version.sh
# Docker Hub shows its own copy of these files.
for file in compose.yml searxng.yml; do
    python3 -Ic 'import sys; sys.exit(open(sys.argv[1]).read() not in open("DOCKERHUB.md").read())' "$file" || { echo "DOCKERHUB.md has another $file" >&2; exit 1; }
done
work=$(mktemp -d)
stop() { [[ -z ${server:-} ]] || { kill -INT "$server"; wait "$server" || :; }; rm -rf -- "${work:?}"; }
trap stop EXIT
LD_LIBRARY_PATH=$PG_LIB "$PG_BIN/initdb" -D "$work/data" -U ferret -A trust --no-sync --locale=C -E UTF8 > "$work/log"
LD_LIBRARY_PATH=$PG_LIB "$PG_BIN/postgres" -D "$work/data" -k "$work" -c listen_addresses= -c fsync=off >> "$work/log" 2>&1 &
server=$!
for _ in $(seq 100); do [[ ! -S $work/.s.PGSQL.5432 ]] || break; sleep 0.1; done
export FERRET_TEST_DATABASE="host=$work user=ferret dbname=postgres"
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
