#!/bin/sh
# Host-only watchdog tests. No Android filesystem, root, device or real service.
set -eu
module=$(CDPATH= cd -- "$(dirname -- "$0")/../../magisk-picoet-enhance" && pwd)
tmp=$(mktemp -d)
trap 'rm -f "$tmp/functions" "$tmp/recovery.used" "$tmp/automatic.attempts" "$tmp/restarts" "$tmp/injection.blocked"; rmdir "$tmp"' EXIT

# Load the same functions used by the public ensure command without running its root-only dispatch.
awk '/^\[ "\$\(id -u\)"/ { found=1; exit } { print } END { exit !found }' "$module/picoet.sh" > "$tmp/functions"
. "$tmp/functions"
STATE_DIR=$tmp
RECOVERY_USED=$tmp/recovery.used
AUTO_ATTEMPTS=$tmp/automatic.attempts
BLOCKED=$tmp/injection.blocked
UNSAFE_INSTANCE=$tmp/unsafe.instance
UNSAFE_HANDLED=$tmp/unsafe.handled
MODE=ensure
BIN=fixture_read
log() { echo "$*"; }
mapped_exec() { return 0; }
service_identity() { echo "$identity"; }
getprop() {
    case "$1" in
        sys.boot_completed) echo 1 ;;
        init.svc.*) echo running ;;
    esac
}
resetprop() { :; }
fixture_read() {
    [ "$1" = --read-file ] || exit 2
    case "$2" in
        "$MODE_FILE") echo "$saved" ;;
        "$RUNTIME_DIR/123.state") echo "$record" ;;
        *) return 1 ;;
    esac
}
dumpsys() {
    echo "ET algorithm is not started"
    echo "FT algorithm is not started"
    [ "$clients" != unknown ] || return 0
    echo "IPD algorithm is not started"
    if [ "$clients" = active ]; then
        echo "ET algorithm is started"
    else
        echo "There is $clients clients"
    fi
}
setprop() {
    [ "$*" = "ctl.restart $SERVICE" ] || exit 2
    echo restart >> "$tmp/restarts"
}
check() {
    inject_now || :
    count=$(wc -l < "$tmp/restarts")
    [ "$count" -eq "$1" ] || { echo "FAIL $2: expected $1 restarts, saw $count"; exit 1; }
}
: > "$tmp/restarts"
echo '123:456 1 0' > "$AUTO_ATTEMPTS"
identity=123:456
saved=dual
clients=0
failure='5 123 456 failed_alloc off on 90 90 8 1 1 1'
for phase in ready pending initializing failed; do
    record="5 123 456 $phase off on 90 90 8 1 1 1"
    check 0 "$phase must not request an allocation retry"
done
record='5 123 455 failed_alloc off on 90 90 8 1 1 1'
check 0 "stale service instance"
record='5 123 456 failed_alloc off on 91 90 8 1 1 1'
check 0 "malformed runtime report"
record=$failure
saved=off
check 0 "enhancement disabled"
saved=dual
MODE=apply-module
check 0 "manual apply must not restart twice"
MODE=ensure
clients=1
check 0 "active client"
clients=active
check 0 "active algorithm without a client count"
clients=unknown
check 0 "incomplete service status"
clients=0
echo '122:456 1 0' > "$AUTO_ATTEMPTS"
check 0 "another instance owns the attempt"
echo '123:456 3 0' > "$AUTO_ATTEMPTS"
check 0 "unstable instance limit"
echo '123:456 1 0' > "$AUTO_ATTEMPTS"
[ ! -e "$RECOVERY_USED" ] || exit 1
echo '111:222 rc=5' > "$RECOVERY_USED"
check 0 "previous recovery already consumed the shared budget"
rm -f "$RECOVERY_USED"
check 1 "idle after a clean allocation failure"
[ "$PHASE" = failed ] && [ "$APPLIED_MODE" = off ] || exit 1
check 1 "another watchdog tick before the service exits"
identity=123:789
echo '123:789 2 0' > "$AUTO_ATTEMPTS"
record='5 123 789 failed_alloc off on 90 90 8 1 1 1'
check 1 "the replacement cannot spend the budget again"
identity=123:999
echo '123:999 1 0' > "$AUTO_ATTEMPTS"
record='5 123 999 ready dual on 90 90 8 1 1 1'
check 1 "recovered instance"
[ "$PHASE" = ready ] && [ "$APPLIED_MODE" = dual ] || exit 1
echo "PASS: allocation failure recovery"
