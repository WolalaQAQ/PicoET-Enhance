#!/bin/sh
# Host-only watchdog tests. No Android filesystem, root, device or real service.
set -eu
module=$(CDPATH= cd -- "$(dirname -- "$0")/../../magisk-picoet-enhance" && pwd)
tmp=$(mktemp -d)
trap '[ -n "${tmp:-}" ] && rm -rf "$tmp"' EXIT

# Load the same functions used by the public ensure command without running its root-only dispatch.
awk '/^\[ "\$\(id -u\)"/ { found=1; exit } { print } END { exit !found }' "$module/picoet.sh" > "$tmp/functions"
. "$tmp/functions"
STATE_DIR=$tmp
RECOVERY_USED=$tmp/recovery.used
AUTO_ATTEMPTS=$tmp/automatic.attempts
MANUAL_INSTANCE=$tmp/manual.instance
ALLOC_POLL=$tmp/alloc.poll
BLOCKED=$tmp/injection.blocked
UNSAFE_INSTANCE=$tmp/unsafe.instance
UNSAFE_HANDLED=$tmp/unsafe.handled
MODE=ensure
BIN=fixture_bin
LIB=$tmp/libpicoet_hook.so
INJECT_SHA=
PAYLOAD_SHA=
: > "$LIB"
now_sec=1000
mapped=1
setprop_fail=0
: > "$tmp/dumpsys.calls"
log() { echo "$*"; }
monotonic_seconds() { echo "$now_sec"; }
mapped_exec() { [ "$mapped" = 1 ]; }
service_identity() { echo "$identity"; }
verify_artifacts() { :; }
prepare_runtime() { :; }
getprop() {
    case "$1" in
        sys.boot_completed) echo 1 ;;
        init.svc.*) echo running ;;
    esac
}
resetprop() { :; }
fixture_bin() {
    case "$1" in
        --read-file)
            case "$2" in
                "$MODE_FILE") echo "$saved" ;;
                "$RUNTIME_DIR/${identity%%:*}.state") echo "$record" ;;
                *) return 1 ;;
            esac
            ;;
        *)
            # Simulate a synchronous injection whose payload immediately maps and publishes $record.
            mapped=1
            return 0
            ;;
    esac
}
dumpsys() {
    echo call >> "$tmp/dumpsys.calls"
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
    [ "$setprop_fail" = 0 ] || return 1
    echo restart >> "$tmp/restarts"
}
expect_run() {
    want_rc=$1
    want_restarts=$2
    desc=$3
    if inject_now; then got_rc=0; else got_rc=$?; fi
    if [ "$got_rc" -ne "$want_rc" ]; then
        echo "FAIL $desc: expected rc=$want_rc, saw rc=$got_rc"
        exit 1
    fi
    count=$(wc -l < "$tmp/restarts")
    if [ "$count" -ne "$want_restarts" ]; then
        echo "FAIL $desc: expected $want_restarts restarts, saw $count"
        exit 1
    fi
}
assert_eq() {
    if [ "$1" != "$2" ]; then
        echo "FAIL $3: expected '$2', saw '$1'"
        exit 1
    fi
}

: > "$tmp/restarts"
echo '123:456 1 0' > "$AUTO_ATTEMPTS"
identity=123:456
saved=dual
clients=0
failure='5 123 456 failed_alloc off on 90 90 8 1 1 1'

# 1. Non-allocation phases must not request an allocation retry.
for phase in ready pending initializing failed; do
    record="5 123 456 $phase off on 90 90 8 1 1 1"
    case "$phase" in
        ready|pending) want=0 ;;
        *) want=1 ;;
    esac
    expect_run "$want" 0 "$phase must not request an allocation retry"
    assert_eq "$PHASE" "$phase" "phase for $phase"
    assert_eq "$RETRY_ALLOC" 0 "retry flag for $phase"
done

# 2. Stale, malformed, wrong-schema, or non-off failed_alloc reports must fail closed to unreported.
for bad in \
    '5 123 455 failed_alloc off on 90 90 8 1 1 1' \
    '5 123 456 failed_alloc off on 91 90 8 1 1 1' \
    '4 123 456 failed_alloc off on 90 90 8 1' \
    '5 123 456 failed_alloc dual on 90 90 8 1 1 1'
do
    record=$bad
    expect_run 1 0 "invalid failed_alloc report rejected ($bad)"
    assert_eq "$PHASE" unreported "rejected report phase"
    assert_eq "$RETRY_ALLOC" 0 "rejected report retry flag"
done

# 3. Disabled mode must not retry.
record=$failure
saved=off
expect_run 0 0 "enhancement disabled"
saved=dual

# 4. A manually restarted instance must not be restarted a second time even on subsequent ensure ticks.
echo '123:456' > "$MANUAL_INSTANCE"
expect_run 1 0 "manual instance must not restart twice on ensure"
assert_eq "$PHASE" failed "manual instance phase stays failed"
assert_eq "$RETRY_ALLOC" 1 "manual instance parsed failed_alloc"
rm -f "$MANUAL_INSTANCE"

# 5. Busy clients and incomplete service reports defer and respect busy cooldown without hammering dumpsys.
: > "$tmp/dumpsys.calls"
clients=1
expect_run 1 0 "active client defers restart"
assert_eq "$(wc -l < "$tmp/dumpsys.calls" | tr -d ' ')" 1 "first busy check queries dumpsys"
[ -f "$ALLOC_POLL" ] || { echo "FAIL: alloc.poll not written"; exit 1; }
now_sec=$((now_sec + 5))
clients=0
expect_run 1 0 "cooldown suppresses dumpsys within window"
assert_eq "$(wc -l < "$tmp/dumpsys.calls" | tr -d ' ')" 1 "cooldown skipped dumpsys"
now_sec=$((now_sec + ALLOC_BUSY_COOLDOWN))
clients=active
expect_run 1 0 "active algorithm without client count defers restart"
assert_eq "$(wc -l < "$tmp/dumpsys.calls" | tr -d ' ')" 2 "rechecked dumpsys after cooldown"
now_sec=$((now_sec + ALLOC_BUSY_COOLDOWN))
clients=unknown
expect_run 1 0 "incomplete service status defers restart"
assert_eq "$(wc -l < "$tmp/dumpsys.calls" | tr -d ' ')" 3 "rechecked dumpsys after second cooldown"
now_sec=$((now_sec + ALLOC_BUSY_COOLDOWN))
clients=0

# 6. Automatic budget gating: foreign token, missing file, stable (0), limit reached (3).
echo '122:456 1 0' > "$AUTO_ATTEMPTS"
expect_run 1 0 "another instance owns the attempt"
rm -f "$AUTO_ATTEMPTS"
expect_run 1 0 "missing automatic.attempts file"
echo '123:456 0 100' > "$AUTO_ATTEMPTS"
expect_run 1 0 "stable count=0 instance"
echo '123:456 3 0' > "$AUTO_ATTEMPTS"
expect_run 1 0 "unstable instance limit reached"
echo '123:456 1 0' > "$AUTO_ATTEMPTS"

# 7. Existing shared recovery budget blocks allocation retry.
[ ! -e "$RECOVERY_USED" ] || exit 1
echo '111:222 rc=5' > "$RECOVERY_USED"
expect_run 1 0 "previous recovery already consumed the shared budget"
rm -f "$RECOVERY_USED"

# 8. Idle clean allocation failure consumes shared budget once and returns rc=7.
expect_run 7 1 "idle after a clean allocation failure"
assert_eq "$PHASE" failed "external phase stays failed"
assert_eq "$APPLIED_MODE" off "external applied mode stays off"
assert_eq "$(cat "$RECOVERY_USED")" "123:456 allocation" "recovery budget marker"
[ ! -e "$ALLOC_POLL" ] || { echo "FAIL: alloc.poll should be cleared on restart"; exit 1; }
[ ! -e "$BLOCKED" ] || { echo "FAIL: blocked should not be set on successful restart"; exit 1; }

# 9. Repeat watchdog tick before service exits must not restart again.
expect_run 1 1 "another watchdog tick before the service exits"

# 10. Replacement failing again cannot spend budget a second time (nor block further natural restarts).
identity=456:789
echo '456:789 2 0' > "$AUTO_ATTEMPTS"
record='5 456 789 failed_alloc off on 90 90 8 1 1 1'
expect_run 1 1 "replacement cannot spend the budget again"
[ ! -e "$BLOCKED" ] || { echo "FAIL: second failed_alloc should not set blocked"; exit 1; }

# 11. Shared budget reverse closure: unsafe rc=5 after allocation budget triggers block_injection.
rc=5
if recover_service '456:789'; then
    echo "FAIL: recover_service must fail once allocation spent recovery.used"
    exit 1
fi
[ -f "$BLOCKED" ] || { echo "FAIL: recover_service must block when budget exhausted by allocation"; exit 1; }
rm -f "$BLOCKED" "$RECOVERY_USED" "$ALLOC_POLL"

# 12. Synchronous failed_alloc on initial injection immediately requests idle restart (rc=7) without waiting a tick.
identity=789:111
rm -f "$AUTO_ATTEMPTS"
mapped=0
record='5 789 111 failed_alloc off on 90 90 8 1 1 1'
expect_run 7 2 "synchronous allocation failure restarts in same ensure tick"
assert_eq "$(cat "$RECOVERY_USED")" "789:111 allocation" "sync recovery budget marker"

# 13. setprop ctl.restart failure must persist blocked state.
rm -f "$RECOVERY_USED" "$BLOCKED" "$ALLOC_POLL"
identity=789:222
echo '789:222 1 0' > "$AUTO_ATTEMPTS"
mapped=1
record='5 789 222 failed_alloc off on 90 90 8 1 1 1'
setprop_fail=1
expect_run 1 2 "setprop restart failure blocks automatic injection"
[ -f "$BLOCKED" ] || { echo "FAIL: failed ctl.restart must set blocked"; exit 1; }
setprop_fail=0
rm -f "$BLOCKED" "$RECOVERY_USED"

# 14. Recovered instance transitions cleanly to ready / dual.
identity=789:999
echo '789:999 1 0' > "$AUTO_ATTEMPTS"
record='5 789 999 ready dual on 90 90 8 1 1 1'
expect_run 0 2 "recovered instance"
assert_eq "$PHASE" ready "recovered phase"
assert_eq "$APPLIED_MODE" dual "recovered mode"

# 15. A manual replacement can appear before its Binder service is ready.
# Exercise the actual restart path. No wall clock waits or real service calls.
(
    service_pid() { echo 789; }
    sleep() { :; }
    identity=888:123
    record='5 888 123 failed_alloc off on 90 90 8 1 1 1'
    mapped=0
    clients=unknown
    MODE=dual
    : > "$tmp/restarts"
    rm -f "$MANUAL_INSTANCE" "$AUTO_ATTEMPTS" "$RECOVERY_USED"
    if (restart_and_inject) > "$tmp/manual.log" 2>&1; then
        echo "FAIL: manual apply should time out waiting for Binder"
        exit 1
    fi
    grep -q "service did not become Binder-ready" "$tmp/manual.log" || {
        cat "$tmp/manual.log"
        exit 1
    }
    clients=0
    MODE=ensure
    expect_run 1 1 "late Binder readiness does not restart the manual instance twice"
    assert_eq "$(cat "$MANUAL_INSTANCE")" "$identity" "manual identity retained on timeout"
    [ ! -e "$RECOVERY_USED" ] || { echo "FAIL: manual timeout spent the recovery budget"; exit 1; }
    # A different process must still be eligible for its own automatic attempt.
    identity=889:124
    record='5 889 124 failed_alloc off on 90 90 8 1 1 1'
    mapped=0
    expect_run 7 2 "manual marker does not suppress recovery of a later instance"
)

echo "PASS: allocation failure recovery"
