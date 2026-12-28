#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Conformance check of a kernel module's control surface (contract in
# surface.tsv, explained in docs/surface.md):
#
#   surface-check.sh [--root DIR] [--no-write] [-v] CLASS
#
# CLASS is the module's device class: ruxone or ruxone_c. Checks every
# attribute of surface.tsv for presence, mode and value format, abi, the
# features tokens against what exists, the receivers' and controllers'
# consistency, each connected controller's input device against
# evdev-layout.txt, and (as root on the real /sys, unless --no-write) that
# out-of-range writes to a ready receiver and a connected controller fail
# with EINVAL; restart and disconnect only with --destructive. Run it in the test guest with a bound
# receiver, ideally with a connected pad; parts that need one are SKIP
# without it. --root DIR checks a fixture tree from make-fixture.sh instead
# (DIR/sys); writes are then skipped. -v also prints what passed.
#
# Never loads, unloads, binds or unbinds a driver, and never prints a serial.
# The invalid writes are all values a module must refuse; a module that
# accepts one may act on it (open pairing for an hour, play rumble, change a
# setting). Readable attributes get their old value back after an accepted
# write; restart and disconnect (drop pads) are tested only with --destructive.
# Exit status: 0 no FAIL, 1 at least one FAIL, 2 usage.
# Cross checks run through eval (want), and code lists split on purpose.
# shellcheck disable=SC2034,SC2046,SC2086
set -uo pipefail
shopt -s nullglob
# Write errors are matched in English.
export LC_ALL=C
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

usage() { echo "Usage: $0 [--root DIR] [--no-write] [--destructive] [-v] CLASS" >&2; exit 2; }

root="" write=1 destructive=0 verbose=0 class=""
while (($#)); do
  case $1 in
    --root) (($# >= 2)) || usage; root=$(realpath -m -- "$2"); shift 2 ;;
    --no-write) write=0; shift ;;
    --destructive) destructive=1; shift ;;
    -v) verbose=1; shift ;;
    -*) usage ;;
    *) [[ -z $class ]] || usage; class=$1; shift ;;
  esac
done
[[ $class =~ ^[a-z][a-z0-9_]*$ ]] || usage

passes=0 fails=0 warns=0 skips=0
pass() { passes=$((passes + 1)); ((verbose)) && echo "PASS $*"; return 0; }
fail() { fails=$((fails + 1)); echo "FAIL $*"; }
warn() { warns=$((warns + 1)); echo "WARN $*"; }
skip() { skips=$((skips + 1)); echo "SKIP $*"; }

sys=$root/sys
# Capability bitmaps are printed in the kernel's longs: the kernel's machine.
if [[ -z $root ]]; then
  case $(uname -m) in
    x86_64 | aarch64 | arm64 | riscv64 | ppc64* | s390x | loongarch64 | mips64*) SURFACE_LONG_BITS=64 ;;
    *) SURFACE_LONG_BITS=32 ;;
  esac
fi
classdir=$sys/class/$class
# Paths are printed relative to the root, as they would be in /sys.
show() { echo "${1#"$root"}"; }

if [[ ! -d $classdir ]]; then
  fail "$(show "$classdir") missing: module not loaded or not a contract module"
  echo "surface-check $class: $passes passed, $fails failed, $warns warnings, $skips skipped"
  exit 1
fi

# --- features -------------------------------------------------------------
features=""
[[ -r $classdir/features ]] && features=$(<"$classdir/features")
has() { [[ $1 == - || " $features " == *" $1 "* ]]; }

# --- value formats --------------------------------------------------------
# valid FORMAT VALUE
valid() {
  local format=$1 v=$2
  case $format in
    abi) [[ $v =~ ^[0-9]+\.[0-9]+$ ]] ;;
    tokens) [[ -z $v || $v =~ ^[a-z][a-z-]*( [a-z][a-z-]*)*$ ]] ;;
    products) [[ $v =~ ^[0-9a-f]{4}( [0-9a-f]{4})*$ ]] ;;
    line) [[ $v != *$'\n'* ]] ;;
    nonempty) [[ -n $v && $v != *$'\n'* ]] ;;
    uint) [[ $v =~ ^(0|[1-9][0-9]*)$ ]] ;;
    hex4) [[ $v =~ ^[0-9a-f]{4}$ ]] ;;
    fwversion) [[ -z $v || $v =~ ^[0-9]+\.[0-9]+$ ]] ;;
    fwversion4) [[ -z $v || $v =~ ^[0-9]+(\.[0-9]+){3}$ ]] ;;
    sha256) [[ -z $v || $v =~ ^[0-9a-f]{64}$ ]] ;;
    bool) [[ $v == 0 || $v == 1 ]] ;;
    range:*)
      local r=${format#range:}
      [[ $v =~ ^(0|[1-9][0-9]*)$ ]] && ((${#v} < 10 && v >= ${r%-*} && v <= ${r#*-}))
      ;;
    enum:*)
      local IFS=/ e
      for e in ${format#enum:}; do [[ $v == "$e" ]] && return 0; done
      return 1
      ;;
    *) return 1 ;;
  esac
}

# Values read by check_object, by attribute name, for the cross checks.
declare -A val

# no_remote_wakeup USBDIR: the USB configuration says it cannot wake the
# host (bmAttributes bit 5). The kernel then has no power/wakeup for it.
no_remote_wakeup() {
  local attributes
  attributes=$(cat "$1/bmAttributes" 2>/dev/null)
  [[ $attributes =~ ^[0-9a-f]+$ ]] && (((16#$attributes & 0x20) == 0))
}

# check_object OBJECT DIR LABEL: presence, mode and format of OBJECT's attributes.
check_object() {
  local object=$1 dir=$2 label=$3
  local attr mode format feature invalid file actual v
  val=()
  while IFS=$'\t' read -r _ attr mode format feature invalid _; do
    file=$dir/$attr
    if [[ ! -e $file ]]; then
      if [[ $attr == power/wakeup ]] && no_remote_wakeup "$dir"; then
        skip "$label $attr (the device reports no remote wakeup, as behind some VMs' USB redirection)"
      elif has "$feature"; then
        if [[ $feature == - ]]; then
          fail "$label $attr missing"
        else
          fail "$label $attr missing, but features has $feature"
        fi
      fi
      continue
    fi
    if ! has "$feature"; then
      warn "$label $attr present, but features lacks $feature"
    fi
    actual=$(stat -c %a "$file")
    if [[ $((8#$actual)) -ne $((8#$mode)) ]]; then
      fail "$label $attr mode 0$actual, want $mode"
    else
      pass "$label $attr mode $mode"
    fi
    [[ $format == write ]] && continue
    if [[ ! -r $file ]]; then
      skip "$label $attr not readable (run as root)"
      continue
    fi
    v=$(<"$file")
    val[$attr]=$v
    if valid "$format" "$v"; then
      pass "$label $attr format"
    elif [[ $attr == serial ]]; then
      fail "$label $attr format (value not shown)"
    else
      fail "$label $attr value '$v' is not $format"
    fi
  done < <(table_rows "$object")
}

# want CONDITION MESSAGE: a cross check.
want() {
  if eval "$1"; then pass "$2"; else fail "$2"; fi
}

# --- class and module -----------------------------------------------------
check_object class "$classdir" "class $class:"
abi=${val[abi]-}
if [[ -n $abi ]]; then
  want '[[ ${abi%%.*} == "$SURFACE_ABI_MAJOR" ]]' "class $class: abi $abi has major $SURFACE_ABI_MAJOR"
fi
supported=${val[supported_products]-}
for t in $features; do
  if [[ " $DAEMON_TOKENS " == *" $t "* ]]; then
    fail "class $class: features has $t, which only ruxoned may add"
  elif [[ " $MODULE_TOKENS " != *" $t "* ]]; then
    fail "class $class: features has unknown token $t"
  fi
done
if [[ -d $sys/module/$class ]]; then
  if [[ -e $sys/module/$class/version ]]; then
    check_object module "$sys/module/$class" "module $class:"
  else
    fail "module $class: version missing (MODULE_VERSION)"
  fi
else
  fail "module $class: $(show "$sys/module/$class") missing"
fi

# --- devices --------------------------------------------------------------
receivers=() controllers=()
for link in "$classdir"/*; do
  [[ -L $link || -d $link ]] || continue
  name=${link##*/}
  if [[ $name =~ ^rx[0-9]+$ ]]; then
    receivers+=("$name")
  elif [[ $name =~ ^rx[0-9]+gip[0-9]+$ ]]; then
    controllers+=("$name")
  fi
done
((${#receivers[@]})) || skip "no receiver bound to $class: receiver and controller checks"

# devtype DIR: DEVTYPE from the device's uevent file.
devtype() { sed -n 's/^DEVTYPE=//p' "$1/uevent" 2>/dev/null; }

for rx in "${receivers[@]}"; do
  dir=$(realpath "$classdir/$rx")
  label="receiver $rx:"
  check_object receiver "$dir" "$label"
  want '[[ $(devtype "$dir") == receiver ]]' "$label uevent DEVTYPE=receiver"
  state=${val[state]-}
  detail=${val[state_detail]-}
  if [[ $state == no-firmware || $state == error ]]; then
    want '[[ -n $detail ]]' "$label state_detail set in state $state"
  elif [[ -v val[state_detail] && $state != ready ]]; then  # ready: a warning or nothing
    want '[[ -z $detail ]]' "$label state_detail empty in state $state"
  fi
  if [[ $state != ready && -v val[channel] ]]; then
    want '[[ ${val[channel]} == 0 ]]' "$label channel 0 while $state"
  fi
  if [[ -v val[firmware_name] && -z ${val[firmware_name]} && -v val[firmware_sha256] ]]; then
    want '[[ -z ${val[firmware_sha256]} ]]' "$label firmware_sha256 empty without firmware_name"
  fi
  if [[ -v val[pairing] ]]; then
    [[ $state == ready ]] || want '[[ ${val[pairing]} == 0 ]]' "$label pairing 0 while $state"
    if [[ -v val[pairing_ends] ]]; then
      want '[[ (${val[pairing]} == 0 && ${val[pairing_ends]} == 0) || (${val[pairing]} != 0 && ${val[pairing_ends]} != 0) ]]' "$label pairing and pairing_ends both 0 or both set"
    fi
  fi
  # The USB device: the first ancestor with idVendor (above the interface
  # and the class glue directory).
  usb=$dir
  while [[ $usb == "$sys"/devices/* && ! -e $usb/idVendor ]]; do usb=$(dirname "$usb"); done
  if [[ -e $usb/idVendor ]]; then
    check_object usb "$usb" "$label USB"
    product=${val[idProduct]-}
    want '[[ " $supported " == *" $product "* ]]' "$label USB product $product in supported_products"
    if has wake && ! no_remote_wakeup "$usb"; then
      want '[[ -e $usb/power/wakeup ]]' "$label USB power/wakeup for feature wake"
    fi
  else
    fail "$label no USB device above $(show "$dir")"
  fi
done

# --- evdev ----------------------------------------------------------------
# abs_ranges INPUTDIR: "code min max fuzz flat" lines of the input device.
# Real devices: EVIOCGABS on its event node (python3); fixtures: absinfo.
abs_ranges() {
  local in=$1
  shift
  if [[ -n $root ]]; then
    [[ -r $in/absinfo ]] && cat "$in/absinfo"
    return
  fi
  local ev
  local -a evs=("$in"/event*)
  ((${#evs[@]})) || return 1
  ev=${evs[0]##*/}
  [[ -c /dev/input/$ev ]] && command -v python3 >/dev/null || return 1
  python3 -I - "/dev/input/$ev" "$@" 2>/dev/null <<'PY'
import fcntl, struct, sys
with open(sys.argv[1], "rb") as dev:
    for code in sys.argv[2:]:
        code = int(code, 0)
        buf = bytearray(24)
        fcntl.ioctl(dev, 0x80184540 + code, buf)
        _value, lo, hi, fuzz, flat, _res = struct.unpack("6i", buf)
        print(f"{code:#04x} {lo} {hi} {fuzz} {flat}")
PY
}

# children DIR SUBSYSTEM: the child devices of DIR in SUBSYSTEM. Children
# of a class device sit directly under it (no glue directory).
children() {
  local d
  for d in "$1"/*/; do
    d=${d%/}
    [[ -L $d/subsystem && $(basename "$(readlink "$d/subsystem")") == "$2" ]] && echo "$d"
  done
  return 0
}

# norm HEX...: decimal, one per line, sorted.
norm() { local c; for c in "$@"; do echo $((c)); done | sort -n; }

check_input() {
  local dir=$1 label=$2 vendor=$3 product=$4 fw=$5
  local -a ins
  # A plugged-in Chatpad is a second one.
  mapfile -t ins < <(while read -r d; do
    [[ $(<"$d/name") == *Chatpad* ]] || echo "$d"
  done < <(children "$dir" input))
  if ((${#ins[@]} == 0)); then
    fail "$label connected but no input device"
    return
  fi
  ((${#ins[@]} == 1)) || fail "$label ${#ins[@]} input devices, want 1"
  local in=${ins[0]}
  compgen -G "$in/event*" >/dev/null || fail "$label input device has no event node"
  local have_keys
  have_keys=$(bitmap_decode "$(<"$in/capabilities/key")" | sort -n)
  if ! grep -qx 317 <<<"$have_keys"; then
    skip "$label input device is not a gamepad (no BTN_THUMBL); only gamepads have a layout fixture"
    return
  fi
  local name bus
  name=$(<"$in/name")
  want '[[ $name == "$(layout_identity name)" ]]' "$label input name '$name'"
  bus=$(<"$in/id/bustype")
  want '[[ $((16#$bus)) == $(($(layout_identity bus))) ]]' "$label input bus 0x$bus, want $(layout_identity bus)"
  want '[[ $(<"$in/id/vendor") == "$vendor" ]]' "$label input vendor matches vendor_id"
  want '[[ $(<"$in/id/product") == "$product" ]]' "$label input product matches product_id"
  if [[ $fw =~ ^([0-9]+)\.([0-9]+)$ ]]; then
    local version
    version=$(printf '%04x' $(((BASH_REMATCH[1] << 8) | BASH_REMATCH[2])))
    want '[[ $(<"$in/id/version") == "$version" ]]' "$label input version $version (firmware $fw)"
  fi
  # Keys and axes: base plus share or not plus at most one other group.
  local have_abs have_ff have_ev
  have_abs=$(bitmap_decode "$(<"$in/capabilities/abs")" | sort -n)
  have_ff=$(bitmap_decode "$(cat "$in/capabilities/ff" 2>/dev/null || echo 0)" | sort -n)
  have_ev=$(bitmap_decode "$(<"$in/capabilities/ev")" | sort -n)
  local share other groups k a
  local -a candidates=()
  for share in "" share; do
    for other in "" elite elite2 adaptive; do
      groups=$(echo base $share $other)
      k=$(norm $(for g in $groups; do layout_lines "$g" key | cut -d' ' -f1; done))
      a=$(norm $(for g in $groups; do layout_lines "$g" abs | cut -d' ' -f1; done))
      [[ $k == "$have_keys" && $a == "$have_abs" ]] && candidates+=("$groups")
    done
  done
  if ((${#candidates[@]} == 0)); then
    fail "$label input keys/axes match no layout of evdev-layout.txt (keys: $(echo $have_keys), abs: $(echo $have_abs))"
    return
  fi
  pass "$label input keys and axes"
  # FF bits.
  local want_ff
  want_ff=$(norm $(layout_lines base ff | cut -d' ' -f1))
  if [[ $have_ff == "$want_ff" ]]; then
    pass "$label input FF bits"
  else
    fail "$label input FF bits $(echo $have_ff), want $(echo $want_ff)"
  fi
  local ev_want=("$EV_SYN" "$EV_KEY" "$EV_ABS")
  [[ -n $want_ff ]] && ev_want+=("$EV_FF")
  want '[[ $have_ev == "$(norm "${ev_want[@]}")" ]]' "$label input event types $(echo $have_ev)"
  # Axis ranges; elite and elite2 differ only here.
  local got codes expected matched=""
  codes=$(for g in ${candidates[0]}; do layout_lines "$g" abs | cut -d' ' -f1; done | sort -u)
  if got=$(abs_ranges "$in" $codes) && [[ -n $got ]]; then
    got=$(while read -r c lo hi fz fl; do echo "$((c)) $lo $hi $fz $fl"; done <<<"$got" | sort -n)
    for groups in "${candidates[@]}"; do
      expected=$(for g in $groups; do layout_lines "$g" abs; done | while read -r c _ lo hi fz fl; do echo "$((c)) $lo $hi $fz $fl"; done | sort -n)
      [[ $got == "$expected" ]] && { matched=$groups; break; }
    done
    if [[ -n $matched ]]; then
      pass "$label input axis ranges ($matched)"
    else
      fail "$label input axis ranges match no layout: $(echo $got)"
    fi
  else
    skip "$label input axis ranges (needs root and python3, or the fixture's absinfo)"
  fi
}

# --- controllers ----------------------------------------------------------
connected=0
for ctl in "${controllers[@]}"; do
  dir=$(realpath "$classdir/$ctl")
  label="controller $ctl:"
  check_object controller "$dir" "$label"
  want '[[ $(devtype "$dir") == controller ]]' "$label uevent DEVTYPE=controller"
  state=${val[state]-}
  rx=${ctl%gip*}
  slot=${ctl##*gip}
  want '[[ $(dirname "$dir") == "$(realpath "$classdir/$rx")" ]]' "$label child of receiver $rx"
  [[ -v val[slot] ]] && want '[[ ${val[slot]} == "$slot" ]]' "$label slot ${val[slot]} matches name"
  vendor=${val[vendor_id]-} product=${val[product_id]-} fw=${val[firmware_version]-}
  full=${val[firmware_version_full]-} hw=${val[hardware_version]-}
  if [[ $vendor == 0000 ]]; then
    want '[[ $product == 0000 && -z $fw && -z $full && -z $hw ]]' "$label product_id 0000 and versions empty before the announce"
  else
    want '[[ $full == "$fw".*.* && -n $hw ]]' "$label firmware_version_full starts with firmware_version, hardware_version set"
  fi
  [[ $state == connected ]] && want '[[ $vendor != 0000 ]]' "$label announced (vendor_id) while connected"
  if [[ ${val[authenticated]-} == 1 ]]; then
    want '[[ $state == connected ]]' "$label authenticated only while connected"
  fi
  if [[ ${val[authenticated]-} == 0 && -v val[serial_state] ]]; then
    want '[[ ${val[serial_state]} != known ]]' "$label no serial number without authentication"
  fi
  if [[ -v val[serial_state] && -v val[serial] ]]; then
    if [[ ${val[serial_state]} == known ]]; then
      want '[[ -n ${val[serial]} ]]' "$label serial set when serial_state known"
    else
      want '[[ -z ${val[serial]} ]]' "$label serial empty when serial_state ${val[serial_state]}"
    fi
  fi
  if [[ ${val[chatpad]-} == 1 ]]; then
    want '[[ ${val[serial_state]-} == known ]]' "$label Chatpads on only with a known serial number"
  fi
  battery_type=${val[battery_type]-}
  # Input device: exactly while connected.
  if [[ -n $(children "$dir" input) ]]; then
    has input || warn "$label input device present, but features lacks input"
    [[ $state == connected ]] || fail "$label input device while $state"
  fi
  if [[ $state == connected ]]; then
    connected=$((connected + 1))
    if has input; then
      check_input "$dir" "$label" "$vendor" "$product" "$fw"
    fi
  fi
  # Battery.
  bat=$dir/$class-$ctl-battery
  if [[ -d $bat ]]; then
    check_object battery "$bat" "$label battery"
    if [[ -n $battery_type && -v val[present] ]]; then
      want '[[ (${val[present]} == 0 && $battery_type == none) || (${val[present]} != 0 && $battery_type != none) ]]' "$label battery present ${val[present]} with battery_type $battery_type"
    fi
  elif has battery && [[ $state == connected ]]; then
    fail "$label no power_supply $class-$ctl-battery, but features has battery"
  fi
  while read -r p; do
    [[ -z $p || $p == "$bat" ]] || fail "$label unexpected power_supply ${p##*/}"
  done < <(children "$dir" power_supply)
  # Guide LED.
  led=$dir/$class-$ctl:white:status
  if [[ -d $led ]]; then
    check_object led "$led" "$label LED"
  elif has guide-led && [[ $state == connected ]]; then
    fail "$label no LED $class-$ctl:white:status, but features has guide-led"
  fi
done
((connected)) || skip "no connected controller: input, battery, LED and controller feature checks"
has headset && skip "feature headset: the ALSA card is not checked (needs a headset)"

# --- invalid writes -------------------------------------------------------
# Writes run only on a ready receiver and a connected controller, where a
# range error must be EINVAL (in other states a module may answer EAGAIN
# first). A value a buggy module accepts may act: the previous value of a
# readable attribute is written back afterwards. restart and disconnect drop
# pads when wrongly accepted, so they need --destructive.
DESTRUCTIVE="restart disconnect"

# write_invalid FILE LABEL VALUE...: each write must fail with EINVAL.
write_invalid() {
  local file=$1 label=$2 v out before=""
  shift 2
  # root passes -r also for a write-only attribute, whose read then fails.
  [[ -r $file ]] && before=$(cat "$file" 2>/dev/null)
  for v in "$@"; do
    out=$( { printf '%s' "$v" >"$file"; } 2>&1)
    if [[ $out == *"Invalid argument"* ]]; then
      pass "$label refuses '$v' with EINVAL"
    elif [[ -z $out ]]; then
      fail "$label accepted '$v'"
      if [[ -n $before ]]; then
        { printf '%s' "$before" >"$file"; } 2>/dev/null || warn "$label could not restore '$before'"
      fi
    else
      fail "$label '$v' failed without EINVAL: ${out##*: }"
    fi
  done
}

# writes OBJECT DIR LABEL
writes() {
  local object=$1 dir=$2 label=$3 attr invalid
  local -a values
  while IFS=$'\t' read -r _ attr _ _ _ invalid _; do
    [[ $invalid == - || ! -e $dir/$attr ]] && continue
    if [[ " $DESTRUCTIVE " == *" $attr "* ]] && ((!destructive)); then
      skip "$label $attr invalid writes (--destructive)"
      continue
    fi
    IFS=';' read -r -a values <<<"$invalid"
    write_invalid "$dir/$attr" "$label $attr" "${values[@]}"
  done < <(table_rows "$object")
}

# state DIR: the device's state attribute.
state_of() { cat "$1/state" 2>/dev/null; }

if ((!write)); then
  skip "invalid writes (--no-write)"
elif [[ -n $root ]]; then
  skip "invalid writes (fixture tree: files take any value)"
elif ((EUID != 0)); then
  skip "invalid writes (needs root)"
else
  for rx in "${receivers[@]}"; do
    dir=$(realpath "$classdir/$rx")
    if [[ $(state_of "$dir") == ready ]]; then
      writes receiver "$dir" "receiver $rx:"
    else
      skip "receiver $rx: invalid writes (not ready)"
    fi
  done
  for ctl in "${controllers[@]}"; do
    dir=$(realpath "$classdir/$ctl")
    if [[ $(state_of "$dir") != connected ]]; then
      skip "controller $ctl: invalid writes (not connected)"
      continue
    fi
    writes controller "$dir" "controller $ctl:"
    led=$dir/$class-$ctl:white:status
    [[ -d $led ]] && writes led "$led" "controller $ctl: LED"
  done
fi

echo "surface-check $class: $passes passed, $fails failed, $warns warnings, $skips skipped"
((fails == 0))
