#!/bin/sh
# Publish one scheduled command's result to the node_exporter textfile collector.
set -eu
if [ "$#" -lt 3 ]; then
    echo 'usage: monitor.sh DIRECTORY CHECK_NAME COMMAND [ARG ...]' >&2
    exit 2
fi
dir=$1
name=$2
shift 2
case "$name" in
    ''|*[!a-zA-Z0-9_-]*) echo 'invalid check name' >&2; exit 2 ;;
esac
file="$dir/onto_$name.prom"
last=0
if [ -f "$file" ]; then
    last=$(awk '/^onto_check_last_success_seconds\{/ && $2 ~ /^[0-9]+$/ {print $2; exit}' "$file")
fi
status=0
"$@" >/dev/null || status=$?
now=$(date +%s)
ok=0
if [ "$status" -eq 0 ]; then
    ok=1
    last=$now
fi
tmp=$(mktemp "$file.XXXXXX")
trap 'rm -f "$tmp"' EXIT
cat >"$tmp" <<EOF
onto_check_success{check="$name"} $ok
onto_check_last_run_seconds{check="$name"} $now
onto_check_last_success_seconds{check="$name"} ${last:-0}
EOF
chmod 644 "$tmp"
mv "$tmp" "$file"
exit "$status"
