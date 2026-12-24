#!/bin/sh
# Run on the Linux Compose host. Rollback is promotion of a retained release.
set -eu
case ${1-} in
    ''|*[!a-zA-Z0-9_-]*) echo 'usage: deploy/promote.sh RELEASE_NAME' >&2; exit 2 ;;
esac
[ "$#" -eq 1 ] || exit 2
root=$(dirname "$0")/project
target=releases/$1
exec 9<"$root"
flock -n 9 || { echo 'Another promotion is running' >&2; exit 1; }
[ -L "$root/current" ] && [ ! -L "$root/releases" ] &&
    [ -d "$root/$target" ] && [ ! -L "$root/$target" ] ||
    { echo 'Expected project/current symlink and a real release directory' >&2; exit 1; }

inside() { docker compose exec -T onto "$@"; }
# Check that Compose sees this mount and validate under the service identity.
next=.next-$$
ln -sT "$target" "$root/$next"
trap 'rm -f "$root/$next"' EXIT
# shellcheck disable=SC2016 # Expand inside the container.
inside sh -ec '
    test "$ONTO_DIR" = /project/current
    test "$1" -ef "$2"
    export ONTO_DIR="$1"
    exec sh /start.sh doctor --preflight
' sh "/project/$target" "/project/$next"

counts() {
    metrics=$(inside curl -fsS --max-time 5 http://127.0.0.1:8080/metrics) || return 1
    printf '%s\n' "$metrics" | grep '^onto_reload_total{'
}
before=$(counts)
echo "Switching $(readlink "$root/current") to $target"
mv -Tf "$root/$next" "$root/current"
trap 'echo "Activation unconfirmed. Inspect logs and re-promote a reviewed release if needed." >&2' EXIT
docker compose kill -s HUP onto
for _ in $(seq 1 180); do
    if after=$(counts) && [ "$after" != "$before" ]; then
        # shellcheck disable=SC2016 # Expand inside the container.
        inside sh -ec '
            test /proc/1/cwd -ef "$1"
            curl -fsS --max-time 5 http://127.0.0.1:8080/readyz
        ' sh "/project/$target"
        trap - EXIT
        echo "Activated $target"
        exit 0
    fi
    sleep 1
done
exit 1
