#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Self-test of make-fixture.sh and surface-check.sh, without a module: the
# fixture passes for ruxone and ruxone_c, with all features and with a subset,
# and each broken copy fails with the expected message. Run in CI.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
source "$here/lib.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failures=0

ok() { echo "ok   $*"; }
bad() { echo "BAD  $*"; failures=$((failures + 1)); }

# check NAME CLASS ROOT EXPECT_RC [PATTERN]: run the check; the exit status
# must be EXPECT_RC and the output must contain PATTERN.
check() {
  local name=$1 class=$2 root=$3 rc_want=$4 pattern=${5-} out rc=0
  out=$("$here/surface-check.sh" --root "$root" "$class" 2>&1) || rc=$?
  if [[ $rc != "$rc_want" ]]; then
    bad "$name: exit $rc, want $rc_want"
    echo "$out" | grep -v '^PASS' | sed 's/^/     /'
  elif [[ -n $pattern && $out != *"$pattern"* ]]; then
    bad "$name: output lacks '$pattern'"
    echo "$out" | grep -v '^PASS' | sed 's/^/     /'
  else
    ok "$name"
  fi
}

# fixture CLASS [--features ...]: a new fixture tree; prints its root.
fixture() {
  local class=$1 dir
  shift
  dir=$(mktemp -u -p "$work")
  "$here/make-fixture.sh" "$@" "$class" "$dir" >/dev/null
  echo "$dir"
}

# setv FILE VALUE: overwrite an attribute, keeping its mode.
setv() {
  local mode
  mode=$(stat -c %a "$1")
  chmod u+w "$1"
  printf '%s\n' "$2" >"$1"
  chmod "$mode" "$1"
}

# Capability bitmaps round trip, in the kernel's format.
[[ $(bitmap_encode 0x130 0xa7) == "1000000000000 0 8000000000 0 0" ]] && ok "bitmap_encode" || bad "bitmap_encode"
[[ $(bitmap_decode "100010000 0" | tr '\n' ' ') == "80 96 " ]] && ok "bitmap_decode" || bad "bitmap_decode"
[[ $(bitmap_decode "$(bitmap_encode 0 63 64 0x2c0)" | tr '\n' ' ') == "0 63 64 704 " ]] && ok "bitmap round trip" || bad "bitmap round trip"

for class in ruxone ruxone_c; do
  check "$class fixture passes" "$class" "$(fixture "$class")" 0 "0 failed, 0 warnings"
done
sub=$(fixture ruxone_c --features "pairing input")
check "subset fixture passes" ruxone_c "$sub" 0 "0 failed, 0 warnings"
[[ ! -e $(echo "$sub"/sys/devices/*/*/*/1-1/1-1:1.0/ruxone_c/rx0/rx0gip1/battery_type) && -e $(echo "$sub"/sys/devices/*/*/*/1-1/1-1:1.0/ruxone_c/rx0/rx0gip1/state) ]] && ok "subset leaves out battery_type" || bad "subset has battery_type"

r=$(fixture ruxone)
rx0=$(realpath "$r/sys/class/ruxone/rx0")
rx1=$(realpath "$r/sys/class/ruxone/rx1")
gip1=$rx0/rx0gip1
in1=$(echo "$gip1"/input[0-9]*)

# mutate NAME PATTERN EXPECT_RC COMMAND...: break a new ruxone fixture (same
# paths as $r) with COMMAND run in its root.
mutate() {
  local name=$1 pattern=$2 rc=$3
  shift 3
  # A new fixture, not a copy: write-only attributes cannot be read to copy.
  local copy
  copy=$(fixture ruxone)
  (cd "$copy" && "$@")
  check "$name" ruxone "$copy" "$rc" "$pattern"
}
rel() { echo "${1#"$r"/}"; }

mutate "missing attribute of a reported feature" "pairing missing, but features has pairing" 1 rm "$(rel "$rx0")/pairing"
mutate "wrong mode" "abi mode 0644, want 0444" 1 chmod 0644 sys/class/ruxone/abi
mutate "other abi major" "has major 1" 1 setv sys/class/ruxone/abi 2.0
mutate "bad number" "channel value 'x' is not uint" 1 setv "$(rel "$rx0")/channel" x
mutate "out of range" "pairing value '3601' is not range:0-3600" 1 setv "$(rel "$rx0")/pairing" 3601
mutate "daemon token from a module" "only ruxoned may add" 1 setv sys/class/ruxone/features "pairing tuning"
mutate "unknown token" "unknown token frobnicate" 1 setv sys/class/ruxone/features "$(cat "$r/sys/class/ruxone/features") frobnicate"
mutate "attribute without its token" "present, but features lacks battery" 0 setv sys/class/ruxone/features "pairing input rumble rumble-strength trigger-rumble guide-led power-off wake serial"
mutate "missing module version" "MODULE_VERSION" 1 rm sys/module/ruxone/version
mutate "state_detail missing in no-firmware" "state_detail set in state no-firmware" 1 setv "$(rel "$rx1")/state_detail" ""
startdetail() { setv "$(rel "$rx0")/state" starting; setv "$(rel "$rx0")/state_detail" x; }
mutate "a warning with ready" "0 failed" 0 setv "$(rel "$rx0")/state_detail" "the radio seems to send no beacons"
mutate "state_detail while starting" "state_detail empty in state starting" 1 startdetail
mutate "pairing_ends without pairing" "pairing and pairing_ends both 0 or both set" 1 setv "$(rel "$rx0")/pairing" 0
mutate "USB product not supported" "in supported_products" 1 setv "$(rel "$rx0")/../../../idProduct" 0b12
wakeup() { rm "$(rel "$rx0")/../../../power/wakeup"; echo "$1" >"$(rel "$rx0")/../../../bmAttributes"; }
mutate "no wakeup file on a device that can wake" "power/wakeup missing" 1 wakeup a0
mutate "no wakeup file on a device that cannot wake" "reports no remote wakeup" 0 wakeup 80
mutate "no wakeup file and no attributes to excuse it" "power/wakeup missing" 1 rm "$(rel "$rx0")/../../../power/wakeup"
mutate "missing LED" "no LED ruxone-rx0gip1:white:status" 1 rm -r "$(rel "$gip1")/ruxone-rx0gip1:white:status"
mutate "missing battery" "no power_supply ruxone-rx0gip1-battery" 1 rm -r "$(rel "$gip1")/ruxone-rx0gip1-battery"
mutate "battery present without battery" "battery present 1 with battery_type none" 1 setv "$(rel "$gip1")/battery_type" none
mutate "serial known but empty" "serial set when serial_state known" 1 setv "$(rel "$gip1")/serial" ""
mutate "another full firmware version" "firmware_version_full starts with firmware_version" 1 setv "$(rel "$gip1")/firmware_version_full" 5.1.6.0
mutate "full firmware version with two numbers" "firmware_version_full" 1 setv "$(rel "$gip1")/firmware_version_full" 5.17
mutate "serial without authentication" "no serial number without authentication" 1 setv "$(rel "$gip1")/authenticated" 0
mutate "Chatpads on without a serial number" "Chatpads on only with a known serial number" 1 setv "$(rel "$rx0")/rx0gip2/chatpad" 1
mutate "Chatpads on with a serial number" "0 failed, 0 warnings" 0 setv "$(rel "$gip1")/chatpad" 1
mutate "authenticated while connecting" "authenticated only while connected" 1 setv "$(rel "$rx0")/rx0gip3/authenticated" 1
mutate "input device while connecting" "input device while connecting" 1 cp -a "$(rel "$in1")" "$(rel "$rx0")/rx0gip3/"
mutate "no input device while connected" "connected but no input device" 1 rm -r "$(rel "$in1")"
mutate "wrong bus" "input bus 0x0003" 1 setv "$(rel "$in1")/id/bustype" 0003
mutate "wrong name" "input name 'Xbox Wireless Controller'" 1 setv "$(rel "$in1")/name" "Xbox Wireless Controller"
mutate "wrong version" "input version 0511" 1 setv "$(rel "$in1")/id/version" 0105
mutate "missing key" "match no layout" 1 setv "$(rel "$in1")/capabilities/key" "7cda000000000000 0 8000000000 0 0"
mutate "wrong axis range" "axis ranges match no layout" 1 sed -i 's/^0x00 -32768 32767 16 128$/0x00 -32768 32767 0 0/' "$(rel "$in1")/absinfo"
mutate "no periodic FF bits" "input FF bits" 1 setv "$(rel "$in1")/capabilities/ff" "100010000 0"
mutate "other FF bits" "input FF bits" 1 setv "$(rel "$in1")/capabilities/ff" "10000 0"
second() { cp -a "$(rel "$in1")" "$(rel "$gip1")/input99"; setv "$(rel "$gip1")/input99/name" "$1"; }
mutate "a Chatpad beside the gamepad" "0 failed, 0 warnings" 0 second "Microsoft Xbox Chatpad"
mutate "a second gamepad" "2 input devices, want 1" 1 second "Microsoft Xbox Controller"
notpad() { setv "$(rel "$in1")/capabilities/key" "0 0 0 0 0"; setv "$(rel "$in1")/name" "Xbox Racing Wheel"; }
mutate "not a gamepad is skipped" "is not a gamepad" 0 notpad
cd "$(dirname "$r")" && check "relative --root" ruxone "$(basename "$r")" 0 "0 failed" && cd - >/dev/null
mutate "no class" "missing: module not loaded" 1 rm -r sys/class/ruxone

if "$here/surface-check.sh" >/dev/null 2>&1; then bad "no class: usage error"; else ok "no class: usage error"; fi

((failures == 0)) && echo "selftest: all passed" || echo "selftest: $failures failed"
((failures == 0))
