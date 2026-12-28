# Source provenance

These developer tools build on the ruxone-us driver crates (GPL-2.0-or-later) from the sibling `ruxone-us` repository (the userspace fork of ruxone). Protocol and register knowledge comes from the GPL-2.0-or-later [xone](https://github.com/dlundqvist/xone) project (Severin von Wnuck-Lipinski and contributors), its [xonedo](https://github.com/jeanbottein/xonedo) fork, and mainline Linux mt76. Keep original notices when directly porting source.

Microsoft's dongle firmware is proprietary and is never committed or distributed here. No raw capture is included.

## Per-tool sources

`firmware/` holds copies of ruxone-us `crates/firmware/digests.txt` and `scripts/fetch-firmware.sh`. Their download URLs, file names and SHA-256 values are derived from xone's `install/firmware.sh`, Copyright (C) 2021 Severin von Wnuck-Lipinski and contributors (GPL-2.0-or-later).

`fixtures/` holds protocol bytes that ruxone-us generates from its own code, whose sources are in the ruxone-us `NOTICE.md`. None comes from a real device's serial, key or radio address. `export.py` is original.

`surface/` and `ci/` are original. `surface/evdev-layout.txt` is generated from ruxone-us `crates/uinput`.

`usb-probe` is original: a read-only descriptor probe over sysfs or libusb enumeration; it never claims an interface.

`controller-test` is original: an evdev input and force-feedback test screen that works with any driver exposing Linux input devices.

`firmware-inspect` checks a local firmware file with `ruxone-firmware`; it never loads it.

`ruxone-dev` drives the receiver through the ruxone-us crates; its receiver session, firmware load, GIP client and uinput code is the ruxone-us runtime (`ruxone-session`, `ruxone-uinput`), where that code and its provenance moved. The numbered, confirmed MCU commands (`--confirm`) follow the xonedo fork of xone (commit `746ad79`, "mt76: confirm MCU commands"), which follows mainline Linux mt76x02u. Its `--windows-like` mode writes the template frames whose layouts were observed in a private capture of Microsoft's Windows driver (see the ruxone-us `NOTICE.md`). The `replay` command is original.

`capture/` tools are original. Register and MCU command names follow xone's `transport/mt76_defs.h` and mainline Linux mt76. Microsoft INIT_GAIN sub-commands are named after xone where it defines them; the others are labels for commands observed in captures of Microsoft's Windows driver.
