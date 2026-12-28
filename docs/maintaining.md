# Maintaining

## CI and ruxone-us

CI checks out `main` of ruxone-us next to this repository. It needs no key, because ruxone-us is public.

## Files that several repositories share

The release script, the changelog settings, the Markdown check and a few others are the same in several repositories. `ci/same-files.sh` lists them and compares the checkouts beside this one. `Check` runs it on every push and weekly. So change such a file in all of them.

## Firmware digests

The SHA-256 digests, file names, cabinet members and download URLs of the receiver firmware have one source: the table in ruxone-us `crates/firmware`, exported as `crates/firmware/digests.txt`. `scripts/fetch-firmware.sh` in ruxone-us, ruxone and ruxone-c embeds that file between its `DIGESTS` markers; the three scripts differ only in their settings block (project name, default output directory).

| File | Purpose |
| --- | --- |
| `firmware/digests.txt` | Copy of ruxone-us `crates/firmware/digests.txt`: `pid file cab-member sha256 source-url`, one receiver per line. Other scripts read it, for example a test guest's setup script. |
| `firmware/fetch-firmware.sh` | Copy of ruxone-us `scripts/fetch-firmware.sh`. |
| `firmware/check-copy.sh` | `firmware/check-copy.sh SCRIPT...`: fails when a fetcher's `DIGESTS` block differs from `digests.txt`, when its code outside the settings block differs from the copy here, or when the settings block holds anything but the project name, the default output directory and comments. |
| `firmware/selftest.sh` | Self-test of the check with broken copies. Runs in CI. |

Never edit these copies by hand. To change a digest, change the ruxone-us table, run `RUXONE_BLESS=1 cargo test -p ruxone-firmware digests`, update its fetcher, then copy both files here and update the ruxone and ruxone-c fetchers; CI here compares the copies with ruxone-us on every push and weekly.
