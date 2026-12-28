# shellcheck shell=bash disable=SC2034
# SPDX-License-Identifier: GPL-2.0-or-later
# Shared by make-fixture.sh, surface-check.sh and selftest.sh. Sourced, not run.

SURFACE_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
SURFACE_TABLE=$SURFACE_DIR/surface.tsv
SURFACE_LAYOUT=$SURFACE_DIR/evdev-layout.txt

# Contract major version this check knows.
SURFACE_ABI_MAJOR=1
# Feature tokens a module may report.
MODULE_TOKENS="pairing input rumble rumble-strength trigger-rumble battery guide-led power-off wake serial headset idle-power-off chatpad"
# Tokens that only ruxoned adds; a module reporting one fails.
DAEMON_TOKENS="names tuning profiles button-map preview"
EV_SYN=0 EV_KEY=1 EV_ABS=3 EV_FF=21
# Bits per long in capability bitmaps: the kernel's; surface-check.sh sets
# it from getconf for the real /sys, fixtures use 64.
SURFACE_LONG_BITS=64

# table_rows OBJECT: the table rows of one object, tab-separated, comments dropped.
table_rows() {
  awk -F'\t' -v o="$1" '!/^#/ && $1 == o' "$SURFACE_TABLE"
}

# bitmap_encode BIT...: a sysfs capability bitmap as the kernel prints it
# (input_print_bitmap): longs from the highest non-zero one down, %lx, space
# separated, zero longs below the first printed as 0. Empty set: "0".
bitmap_encode() {
  local bits=$SURFACE_LONG_BITS b w top=-1 out="" i
  local -a words=()
  for b in "$@"; do
    b=$((b))
    w=$((b / bits))
    words[w]=$(( ${words[w]:-0} | (1 << (b % bits)) ))
    ((w > top)) && top=$w
  done
  ((top < 0)) && { echo 0; return; }
  for ((i = top; i >= 0; i--)); do
    out+="${out:+ }$(printf '%x' "${words[i]:-0}")"
  done
  echo "$out"
}

# bitmap_decode "WORDS": the set bit numbers of a capability bitmap, one per line.
bitmap_decode() {
  local bits=$SURFACE_LONG_BITS
  local -a words
  read -r -a words <<<"$1"
  local n=${#words[@]} i b v
  for ((i = 0; i < n; i++)); do
    v=$((16#${words[n - 1 - i]}))
    for ((b = 0; b < bits; b++)); do
      (( (v >> b) & 1 )) && echo $((i * bits + b))
    done
  done
  return 0
}

# layout_lines GROUP KIND: "code rest..." lines of the evdev layout fixture.
layout_lines() {
  awk -v g="$1" -v k="$2" '!/^#/ && $1 == g && $2 == k { $1 = ""; $2 = ""; sub(/^  /, ""); print }' "$SURFACE_LAYOUT"
}

# layout_identity FIELD: an identity value of the evdev layout fixture.
layout_identity() {
  awk -v f="$1" '!/^#/ && $1 == "identity" && $2 == f { $1 = ""; $2 = ""; sub(/^  /, ""); print }' "$SURFACE_LAYOUT"
}
