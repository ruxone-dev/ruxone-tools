# ruxone-tools

Developer and test tools for the ruxone drivers for Microsoft's Xbox Wireless receivers: [ruxone-us](https://github.com/ruxone-dev/ruxone-us) (userspace) and the kernel modules [ruxone](https://github.com/ruxone-dev/ruxone) and [ruxone-c](https://github.com/ruxone-dev/ruxone-c). You don't need them to use a controller. [Which driver to use](https://github.com/ruxone-dev/ruxone-us/blob/main/docs/comparison.md) compares the three.

**Written with AI.** The code, tests and documentation of this project were written with Claude and Codex. A person decides what is built and tries it with real controllers. For ruxone-us, [what was tested](https://github.com/ruxone-dev/ruxone-us/blob/main/docs/compatibility.md) lists what has run on real hardware and what has not; the other two drivers have a page like it.

Nothing here installs itself. The tools run from the checkout, so removing it removes them.

| Tool | Purpose | Works with |
| --- | --- | --- |
| [`controller-test`](#controller-test) | Test screen for input and rumble | Any driver whose input device has `ruxone` in its name; with `--include-xone` also `Microsoft Xbox Controller`, the name the ruxone drivers and xone give their gamepads |
| [`usb-probe`](usb-probe) | Shows the receiver's USB descriptors. It only reads and never claims the receiver | Any driver |
| [`firmware-inspect`](firmware-inspect) | Checks a firmware file without loading it and names the receiver it is for | – |
| [`ruxone-dev`](docs/ruxone-dev.md) | Runs the receiver by hand: load the firmware, start the radio, pair, watch input, play rumble | ruxone-us code; needs a receiver no driver has |
| [`capture/`](capture/README.md) | Exports and decodes USB captures | Any driver |
| [`surface/`](docs/surface.md) | Checks the kernel modules' status files, and makes a fake set for tests without a receiver | ruxone, ruxone-c, `ruxoned` |
| [`fixtures/`](docs/fixtures.md) | Known-good protocol bytes that all three drivers are tested against | All three |
| [`firmware/`](docs/maintaining.md#firmware-digests) | The firmware digest table, the fetcher and the check of their copies | All three |

Tested on a `045e:02fe` receiver.

## Build

`ruxone-dev` and `firmware-inspect` use the ruxone-us crates by path, so check out both repositories side by side:

```text
some-directory/
├── ruxone-us/
└── ruxone-tools/
```

You need Rust and the `libusb-1.0` development files.

```sh
cargo build --release
```

## controller-test

```sh
cargo run -p ruxone-controller-test -- --help
mkdir -p captures
cargo run -p ruxone-controller-test -- --include-xone --capture captures/session.jsonl   # a new file
```

Keys: `1` to `9` select a controller, `r` rumble, `p`/`f` mark pass/fail, `n` add a note (its text is saved as `[redacted]`), `q` quit. Captures record relative event times, input codes and values and bus/vendor/product IDs; they omit device names, serials and MAC addresses. Review them before sharing.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

`ci/run-local.py` runs the GitHub workflows of all ruxone repositories on your own machine ([how](docs/run-ci-locally.md)). [Maintaining](docs/maintaining.md) covers the access CI needs and changing a firmware digest. [Contributing](CONTRIBUTING.md) says how to report a problem or send a change.

## License

GPL-2.0-or-later. See [LICENSE](LICENSE) and [NOTICE.md](NOTICE.md).

This is an independent project. Microsoft has no part in it and does not endorse it. Microsoft, Xbox and Windows are trademarks of the Microsoft group of companies.
