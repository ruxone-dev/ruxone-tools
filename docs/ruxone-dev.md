# ruxone-dev

Runs the receiver by hand, one step at a time. It uses the same code as the daemon `ruxone-usd` (`ruxone-session` and `ruxone-uinput` in ruxone-us) and never detaches a kernel driver.

| Command | What it does |
| --- | --- |
| `state` | Reads whether the receiver runs a firmware. Changes nothing |
| `load FIRMWARE [--reset]` | Loads the firmware; `--reset` first returns a running receiver to its ROM |
| `radio [OPTIONS] [SECONDS]` | Starts the radio and creates a gamepad for each authenticated controller, with rumble. Needs write access to `/dev/uinput`, usually root. Options: `--pair`, `--scan` or `--channel N` or `--channel auto [--prefer N]`, `--confirm`, `--windows-like`, `--no-uinput` |
| `evdev [DEVICE [SECONDS]]` | Lists those gamepads, or prints the input of one like `evtest` |
| `rumble [DEVICE] [STRONG WEAK [MS]]` | Plays one effect on a gamepad as a game would |
| `pad-selftest [SECONDS]` | Checks the input and rumble path without a receiver |
| `poll [SECONDS]` | Reads and decodes what the receiver sends |
| `watch [SECONDS]` | Reads the firmware state every 50 ms and prints changes. Changes nothing |
| `replay SCRIPT [--confirm] [SECONDS]` | Sends the writes and commands of a [capture](../capture/README.md) |

**The log is private.** It holds every register access and MCU command, MAC addresses and raw frames. Only its owner can read it, and firmware bytes are never in it.

```sh
sudo target/release/ruxone-dev --log state.log state                                   # read-only: cold or warm
sudo target/release/ruxone-dev --log load.log load FIRMWARE --reset                    # ROM reset + full upload
sudo target/release/ruxone-dev --log radio.log radio --channel 165 --confirm --windows-like --pair 60
sudo target/release/ruxone-dev --log evdev.log evdev                                   # list ruxone gamepads
sudo target/release/ruxone-dev --log evdev-watch.log evdev /dev/input/eventN 60        # watch one
sudo target/release/ruxone-dev --log rumble.log rumble /dev/input/eventN 0xffff 0 1000  # strong motor 1 s
```

Use `ruxone-dev radio --channel auto [--prefer N]` to survey channel load with confirmed MCU commands and the Windows-like templates. It prints all 12 measurements, the selected channel, and the operating channel's load every five seconds. Auto mode holds the selected channel for the run.

Each run needs a new log name: `--log` refuses an existing file, except the literal path `/dev/null`, which discards the log. Without `--log` the name is `ruxone-dev-<seconds>-<nanoseconds>-<pid>.log`, unique even for two starts in the same second. The log's first line holds the pid and the wall-clock start time (for matching a USB capture).

A first register read that fails with a control error (seen in the passthrough VM after the link was idle) is tried up to three times in total (at most two retries), each retry on a newly opened session; each retry is logged (`first control read failed`) and noted on stderr.

`--windows-like` is needed for a cold receiver to beacon (see ruxone-us `docs/compatibility.md`). Use it only on a receiver no kernel driver owns (blacklist `mt76x2u`), ideally passed through to a VM, where a failed run is recovered by rerunning or power-cycling the receiver.
