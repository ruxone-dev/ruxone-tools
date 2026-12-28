#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Self-test of check-copy.sh: the copy here passes, other settings pass, and
# each broken copy fails with the expected message. Also checks that the
# fetcher here embeds digests.txt. Run in CI.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failures=0

# check NAME FILE EXPECT_RC [PATTERN]
check() {
  local name=$1 file=$2 rc_want=$3 pattern=${4-} out rc=0
  out=$("$here/check-copy.sh" "$file" 2>&1) || rc=$?
  if [[ $rc == "$rc_want" && ( -z $pattern || $out == *"$pattern"* ) ]]; then
    echo "ok   $name"
  else
    echo "BAD  $name (exit $rc)"; printf '     %s\n' "$out"
    failures=$((failures + 1))
  fi
}

src=$here/fetch-firmware.sh
check "copy here" "$src" 0

sed 's/^project=ruxone-us$/project=ruxone-c/; s|^default_output=/usr/lib/firmware$|default_output=firmware|' "$src" >"$work/settings.sh"
check "other settings" "$work/settings.sh" 0

sed '/^02fe /s/48084d9f/58084d9f/' "$src" >"$work/digest.sh"
check "changed digest" "$work/digest.sh" 1 "DIGESTS block differs"

awk '/^02fe / { next } { print }' "$src" >"$work/row.sh"
check "missing row" "$work/row.sh" 1 "DIGESTS block differs"

sed "s/^  cat <<'DIGESTS'$/  cat <<'TABLE'/; s/^DIGESTS$/TABLE/" "$src" >"$work/markers.sh"
check "no DIGESTS markers" "$work/markers.sh" 1 "DIGESTS block differs"

sed 's/--proto .=https. //' "$src" >"$work/body.sh"
check "changed body" "$work/body.sh" 1 "outside the settings block"

sed '/^# --- end of settings$/d' "$src" >"$work/nosettings.sh"
check "no settings block" "$work/nosettings.sh" 1 "no settings block"

sed 's/^project=ruxone-us$/project=ruxone-us\nsha256sum() { echo 0; }/' "$src" >"$work/code.sh"
check "code in settings block" "$work/code.sh" 1 "more than names and default paths"

# shellcheck disable=SC2016 # a literal $(id) in the copy
sed 's/^project=ruxone-us$/project=$(id)/' "$src" >"$work/subst.sh"
check "substitution in settings" "$work/subst.sh" 1 "more than names and default paths"

check "missing file" "$work/none.sh" 1 "missing"

# The fetcher here embeds the table here.
if diff -q "$here/digests.txt" <(awk '$0 == "DIGESTS" { exit } on { print } $0 == "  cat <<'"'"'DIGESTS'"'"'" { on = 1 }' "$src") >/dev/null; then
  echo "ok   fetch-firmware.sh embeds digests.txt"
else
  echo "BAD  fetch-firmware.sh does not embed digests.txt"; failures=$((failures + 1))
fi

if ((failures)); then
  echo "FAIL: $failures case(s)" >&2; exit 1
fi
echo "selftest passed"
