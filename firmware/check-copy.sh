#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Checks a repository's scripts/fetch-firmware.sh against the copies here:
# its DIGESTS block must equal firmware/digests.txt, and outside the
# settings block it must equal firmware/fetch-firmware.sh. The settings block
# may only set the project name and default output directory.
#
#   firmware/check-copy.sh SCRIPT...
#
# Both files here are copies from ruxone-us (crates/firmware/digests.txt and
# scripts/fetch-firmware.sh); CI compares them with ruxone-us. Never edit them
# by hand.
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

# The embedded table: the lines between "  cat <<'DIGESTS'" and "DIGESTS".
digests_block() {
  awk '$0 == "DIGESTS" && on { done = 1; on = 0; next }
       on { print }
       $0 == "  cat <<'"'"'DIGESTS'"'"'" && !done { on = 1 }' "$1"
}

# The script without its settings block, which only names the project and
# its default paths.
body() {
  awk '$0 == "# --- settings: the only lines that differ between the repositories" { skip = 1 }
       !skip { print }
       $0 == "# --- end of settings" { skip = 0 }' "$1"
}

has_settings() {
  [[ $(grep -cxF '# --- settings: the only lines that differ between the repositories' "$1") == 1 &&
     $(grep -cxF '# --- end of settings' "$1") == 1 ]]
}

# Lines of the settings block that are not a project name, a default output
# directory, the installed-name switch of ruxone-us or a comment.
bad_settings() {
  awk '$0 == "# --- settings: the only lines that differ between the repositories" { on = 1; next }
       $0 == "# --- end of settings" { on = 0 }
       on' "$1" |
    grep -vxE '|#.*|project=[a-z0-9-]+|default_output=[A-Za-z0-9/._-]+|if \[\[ \$\{0##\*/\} == fetch-firmware\.sh \]\]; then|  default_output=firmware|fi' || true
}

(($#)) || { echo "usage: ${0##*/} SCRIPT..." >&2; exit 2; }
status=0
for script; do
  if [[ ! -f $script ]]; then
    echo "FAIL $script: missing" >&2; status=1; continue
  fi
  if ! has_settings "$script"; then
    echo "FAIL $script: no settings block" >&2; status=1; continue
  fi
  bad=$(bad_settings "$script")
  if [[ -n $bad ]]; then
    echo "FAIL $script: settings block holds more than names and default paths:" >&2
    printf '  %s\n' "$bad" >&2
    status=1; continue
  fi
  if ! diff -u --label "ruxone-tools firmware/digests.txt" --label "$script DIGESTS" \
      "$here/digests.txt" <(digests_block "$script") >&2; then
    echo "FAIL $script: DIGESTS block differs from ruxone-tools firmware/digests.txt" >&2
    status=1; continue
  fi
  if ! diff -u --label "ruxone-tools firmware/fetch-firmware.sh" --label "$script" \
      <(body "$here/fetch-firmware.sh") <(body "$script") >&2; then
    echo "FAIL $script: differs from ruxone-tools firmware/fetch-firmware.sh outside the settings block" >&2
    status=1; continue
  fi
  echo "ok   $script: digests and fetcher match ruxone-tools firmware/"
done
exit "$status"
