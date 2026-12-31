#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Fail when a file that several ruxone repositories share is not the same in all
# of them. Change such a file everywhere, or take it off the list here. The
# firmware fetchers are compared by firmware/check-copy.sh.
#
#   ci/same-files.sh [DIR]    DIR holds the repositories (default: beside this one)
set -euo pipefail

cd "${1:-$(dirname "$0")/../..}"
status=0

# same FILE REPOSITORY...
same() {
    local file=$1 first=$2 repository; shift 2
    for repository in "$@"; do
        if cmp "$first/$file" "$repository/$file"; then
            echo "ok: $file, $first and $repository"
        else
            status=1
        fi
    done
}

for file in .markdownlint-cli2.yaml .prettierrc.yaml scripts/lint-md.sh; do
    same "$file" ruxone-us ruxone ruxone-c ruxone-apps ruxone-tools
done
for file in cliff.toml scripts/release.py scripts/registries.sh packaging/build-service.sh .github/workflows/prepare-release.yml; do
    same "$file" ruxone-us ruxone ruxone-c ruxone-apps
done
same scripts/firmware-terms.sh ruxone-us ruxone ruxone-c
same scripts/crate-licenses.py ruxone-us ruxone-apps
for file in .github/workflows/release.yml packaging/ci-build.sh; do
    same "$file" ruxone ruxone-c
done
((status == 0)) || echo "FAIL: shared files differ" >&2
exit "$status"
