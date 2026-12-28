#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Write a fake sysfs tree with the kernel control surface (surface.tsv) and
# gamepad input devices laid out as evdev-layout.txt says, for testing
# surface-check.sh, ruxoned and the apps without a receiver:
#
#   make-fixture.sh [--features "TOKEN..."] CLASS OUTDIR
#   surface-check.sh --root OUTDIR CLASS
#
# CLASS is ruxone or ruxone_c. OUTDIR must not exist; the tree is OUTDIR/sys.
# --features limits the module to these tokens (default: every module token
# but headset); attributes of other tokens are left out, as a module that
# does not do a feature yet leaves them out.
#
# Contents: four receivers (rx0 ready with pairing open, rx1 no-firmware,
# rx2 error, rx3 starting) and on rx0 one controller in each state: gip1 a
# connected Series S (Share, rechargeable battery charging), gip2 a connected
# Elite Series 2 (paddles, no battery), gip3 connecting, gip4
# authenticating, gip5 failed. Serials are made up.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

usage() { echo "Usage: $0 [--features \"TOKEN...\"] CLASS OUTDIR" >&2; exit 2; }

features=${MODULE_TOKENS/ headset/}
while (($#)); do
  case $1 in
    --features) (($# >= 2)) || usage; features=$2; shift 2 ;;
    -h | --help) usage ;;
    -*) usage ;;
    *) break ;;
  esac
done
(($# == 2)) || usage
class=$1 out=$2
[[ $class =~ ^[a-z][a-z0-9_]*$ ]] || { echo "bad class name: $class" >&2; exit 2; }
for t in $features; do
  [[ " $MODULE_TOKENS " == *" $t "* ]] || { echo "not a module token: $t" >&2; exit 2; }
done
[[ ! -e $out ]] || { echo "$out exists; give a new directory" >&2; exit 2; }

has() { [[ $1 == - || " $features " == *" $1 "* ]]; }

# put FILE VALUE MODE: one attribute file.
put() {
  mkdir -p "$(dirname "$1")"
  printf '%s\n' "$2" >"$1"
  chmod "$3" "$1"
}

# register DIR SUBSYSTEM [UEVENT_LINE...]: make DIR a device as sysfs shows
# it: a subsystem link, a link in /sys/class/SUBSYSTEM, a device link to the
# parent device directory, and a uevent file.
register() {
  local dir=$1 subsystem=$2 parent=${3-}
  shift 3
  mkdir -p "$dir" "$sys/class/$subsystem"
  ln -s "$(realpath -m --relative-to="$dir" "$sys/class/$subsystem")" "$dir/subsystem"
  ln -s "$(realpath -m --relative-to="$sys/class/$subsystem" "$dir")" "$sys/class/$subsystem/${dir##*/}"
  [[ -n $parent ]] && ln -s "$(realpath -m --relative-to="$dir" "$parent")" "$dir/device"
  if (($#)); then printf '%s\n' "$@" >"$dir/uevent"; else : >"$dir/uevent"; fi
  chmod 0644 "$dir/uevent"
}

# attrs OBJECT DIR NAME=VALUE...: every table attribute of OBJECT whose
# feature is on, with the value given here or the table's fixture value.
attrs() {
  local object=$1 dir=$2
  shift 2
  local -A given=()
  local kv
  for kv in "$@"; do given[${kv%%=*}]=${kv#*=}; done
  local attr mode format feature fixture value
  while IFS=$'\t' read -r _ attr mode format feature _ fixture; do
    has "$feature" || continue
    if [[ $format == write ]]; then
      value=""
    elif [[ -v given[$attr] ]]; then
      value=${given[$attr]}
    elif [[ $fixture != - ]]; then
      value=$fixture
    else
      echo "make-fixture: no value for $object $attr" >&2
      exit 1
    fi
    if [[ $format == write ]]; then
      mkdir -p "$(dirname "$dir/$attr")"
      : >"$dir/$attr"
      chmod "$mode" "$dir/$attr"
    else
      put "$dir/$attr" "$value" "$mode"
    fi
  done < <(table_rows "$object")
}

sys=$out/sys
mkdir -p "$sys/class/$class"
attrs class "$sys/class/$class" "features=$features"
attrs module "$sys/module/$class"

usb_root=$sys/devices/pci0000:00/0000:00:14.0/usb1
next_input=20

# receiver N PORT NAME=VALUE...: a receiver on USB port 1-PORT; prints its directory.
receiver() {
  local n=$1 port=$2
  shift 2
  local usb=$usb_root/1-$port
  attrs usb "$usb"
  put "$usb/uevent" "DEVTYPE=usb_device" 0644
  put "$usb/1-$port:1.0/uevent" "DEVTYPE=usb_interface" 0644
  # A class device whose parent (the USB interface) has no class sits in a
  # glue directory named after its class (drivers/base/core.c get_device_parent).
  local dir=$usb/1-$port:1.0/$class/rx$n
  attrs receiver "$dir" "$@"
  register "$dir" "$class" "$usb/1-$port:1.0" "DEVTYPE=receiver"
  echo "$dir"
}

# input DIR VENDOR PRODUCT VERSION GROUP...: a gamepad input device with the
# layout groups, as the module would register it.
input() {
  local dir=$1 vendor=$2 product=$3 version=$4
  shift 4
  local n=$next_input
  next_input=$((next_input + 1))
  # Children of a class device sit directly under it, without glue.
  local in=$dir/input$n
  put "$in/name" "$(layout_identity name)" 0444
  register "$in" input "$dir" "NAME=\"$(layout_identity name)\""
  local bus
  bus=$(layout_identity bus)
  put "$in/id/bustype" "$(printf '%04x' "$bus")" 0444
  put "$in/id/vendor" "$vendor" 0444
  put "$in/id/product" "$product" 0444
  put "$in/id/version" "$version" 0444
  local -a keys=() axes=() ffs=()
  local group code rest
  for group in base "$@"; do
    while read -r code _; do keys+=("$code"); done < <(layout_lines "$group" key)
    while read -r code rest; do
      axes+=("$code")
      echo "$code ${rest#* }" >>"$in/absinfo"
    done < <(layout_lines "$group" abs)
    while read -r code _; do ffs+=("$code"); done < <(layout_lines "$group" ff)
  done
  local -a evs=("$EV_SYN" "$EV_KEY" "$EV_ABS")
  ((${#ffs[@]})) && evs+=("$EV_FF")
  put "$in/capabilities/ev" "$(bitmap_encode "${evs[@]}")" 0444
  put "$in/capabilities/key" "$(bitmap_encode "${keys[@]}")" 0444
  put "$in/capabilities/abs" "$(bitmap_encode "${axes[@]}")" 0444
  put "$in/capabilities/ff" "$(bitmap_encode "${ffs[@]}")" 0444
  put "$in/event$n/dev" "13:$((64 + n))" 0444
  register "$in/event$n" input "$in" MAJOR=13 "MINOR=$((64 + n))" "DEVNAME=input/event$n"
}

# controller RXDIR N SLOT STATE NAME=VALUE...: a controller; prints its directory.
controller() {
  local rx=$1 n=$2 slot=$3 state=$4
  shift 4
  local name=rx${n}gip$slot
  local dir=$rx/$name
  attrs controller "$dir" "state=$state" "slot=$slot" "$@"
  register "$dir" "$class" "$rx" "DEVTYPE=controller"
  echo "$dir"
}

battery() {
  has battery || return 0
  local dir=$1 name=$2
  shift 2
  local bat=$dir/$class-$name-battery
  attrs battery "$bat" "$@"
  register "$bat" power_supply "$dir" "POWER_SUPPLY_NAME=$class-$name-battery"
}

led() {
  has guide-led || return 0
  local led=$1/$class-$2:white:status
  attrs led "$led"
  register "$led" leds "$1"
}

pending=(authenticated=0 vendor_id=0000 product_id=0000 firmware_version= firmware_version_full= hardware_version= serial_state=pending serial= battery_type=unknown paired=0)
series_s=(vendor_id=045e product_id=0b12 firmware_version=5.17 firmware_version_full=5.17.6.0 hardware_version=8.2.1.1 battery_type=rechargeable)

rx0=$(receiver 0 1 state=ready state_detail= channel=165 firmware_name=xow_dongle.bin \
  firmware_sha256=0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0 \
  pairing=120 pairing_ends=86400000)
receiver 1 2 state=no-firmware "state_detail=firmware file not found" channel=0 firmware_name=xow_dongle.bin \
  firmware_sha256= pairing=0 pairing_ends=0 >/dev/null
receiver 2 3 state=error "state_detail=radio did not start" channel=0 firmware_name=xow_dongle.bin \
  firmware_sha256= pairing=0 pairing_ends=0 >/dev/null
receiver 3 4 state=starting state_detail= channel=0 firmware_name= firmware_sha256= pairing=0 pairing_ends=0 >/dev/null

pad=$(controller "$rx0" 0 1 connected "${series_s[@]}" authenticated=1 serial_state=known serial=FIXTURE0000001 \
  connected_since=86280000 paired=1)
has input && input "$pad" 045e 0b12 0511 share
battery "$pad" rx0gip1 present=1 capacity_level=High status=Charging
led "$pad" rx0gip1

# In use without authentication: no serial number.
pad=$(controller "$rx0" 0 2 connected authenticated=0 vendor_id=045e product_id=0b00 firmware_version=5.21 \
  firmware_version_full=5.21.4.0 hardware_version=6.1.2.0 \
  battery_type=none serial_state=none serial= connected_since=86290000 paired=0)
has input && input "$pad" 045e 0b00 0515 elite2
battery "$pad" rx0gip2 present=0 capacity_level=Unknown status=Unknown
led "$pad" rx0gip2

controller "$rx0" 0 3 connecting "${pending[@]}" connected_since=86390000 >/dev/null
controller "$rx0" 0 4 authenticating "${series_s[@]}" authenticated=0 serial_state=pending serial= \
  connected_since=86395000 paired=0 >/dev/null
controller "$rx0" 0 5 failed "${series_s[@]}" authenticated=0 serial_state=pending serial= \
  connected_since=86000000 paired=0 >/dev/null

echo "Fixture for class $class in $sys (features: $features)"
