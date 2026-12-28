# Shared protocol fixtures

`fixtures/` holds known-good byte sequences that ruxone, ruxone-c and ruxone-us must all produce or decode the same way, so the three drivers behave the same without hardware. ruxone-us is the reference: its encoders and decoders generate the files. Most of what they cover was checked on hardware with an Xbox One and a Series S; the Elite Series 2 layouts, the arcade stick and wheel requests and the simulated authentication controller come from source only, and each case's `desc` says which. Nothing in them comes from a real device's serial, key or radio address.

| File | Cases |
| --- | --- |
| `gip.txt` | GIP packets the host builds (identify request, power, Guide LED, serial request, rumble, Elite 2 raw report request, arcade stick and wheel report requests, acknowledgements, headset format and volume), chunked transfers in both directions with their acknowledgements, and device packets the host decodes (identify, announce, status and battery, two packets in one radio payload) |
| `input.txt` | Input reports of the Xbox One, the Series S (Share) and the Elite Series 2 in its three firmware layouts (paddles, profile), and the Guide virtual key, each with the evdev state it gives |
| `rumble.txt` | evdev `FF_RUMBLE` effects (magnitudes, gain, two at once) and the rumble packet each gives |
| `auth.txt` | A whole authentication exchange with a simulated controller: every AUTH payload, the link key, and the host's GIP packets including the chunked public key |
| `mt76.txt` | Receiver operations at the mt76 I/O boundary: radio initialisation on channel 165, beacon and templates, pairing on and off, channel switch, pair and associate a controller, encryption, client key, sending GIP and audio, removing a client, receiver LED |

## Where they come from and how they stay current

ruxone-us generates them in `crates/fixtures` (`ruxone-fixtures`) from the same functions the driver runs. Its test `fixtures_are_current` fails when a crate's output no longer matches the checked-in files in `crates/fixtures/data/`. The files here are copies; CI fails when a copy differs from ruxone-us.

After a deliberate protocol change in ruxone-us:

```sh
cd ruxone-us && RUXONE_BLESS=1 cargo test -p ruxone-fixtures   # rewrite, then review the diff
cp crates/fixtures/data/*.txt ../ruxone-tools/fixtures/
```

A change to a fixture is a behaviour change for all three drivers: name it in the commit, and check the kernel modules' tests against the new version.

## Format (version 1)

Plain text, one item per line. `#` starts a comment line. Each file has one `format 1` line before its first case. A case starts with `case <id>` (lower case, digits, `.` and `-`; unique across all files) and runs to the next `case`. Inside a case, the first word of a line says what it is:

| Line | Meaning |
| --- | --- |
| `desc <text>` | What the case shows, and where the evidence comes from |
| `source <text>` | The ruxone-us function that built or decoded the bytes |
| `param <name> <value>` | An input of the case (client, sequence, model, features, effect) |
| `host <hex>` | Bytes the host sends |
| `host-ack <hex>` | An AUTH payload the host sends with the GIP ACKNOWLEDGE option in its header |
| `device <hex>` | Bytes the controller sends |
| `identify <hex>` | A reassembled identify reply payload |
| `key <hex>` | The link key both sides derive |
| `data <hex>` | A frame built by the driver (beacon, template) |
| `event <type> <code> <value> <name>` | Input state after the case: type and code in hex, value in decimal |
| `expect <name> <value...>` | A decoded value (battery level, vendor, class, rumble level) |
| `mcu <command> <hex>` | An MCU command (hex number) and its payload, before the USB transport adds its header |
| `write <address> <value>` | A register write (hex) |
| `read <address> <value>` | A register read and the value the recording returned (hex) |
| `packet <hex>` | A raw bulk OUT packet, already framed |
| `optional <hex>` | An MCU command 0 payload that the receiver may drop (audio) |
| `pause <us>` | A delay in microseconds |

Hex is lower case without separators. Lines with data are in the order they happen. Rules per file:

- **gip.txt, auth.txt:** whole GIP packets (header and payload), except `auth.exchange`, which lists AUTH payloads after reassembly. Sequence numbers are examples.
- **input.txt:** byte numbers in `desc` lines are payload offsets, counted after the GIP header (xpad counts from the header, 4 more). Each case starts from a new pad (every control 0) and decodes one packet. The `event` lines are every value that is not 0 afterwards, sorted by type and code; the order inside one report is not part of the contract. Values are after xone's Y inversion (bitwise NOT, so a resting stick reads -1 on `ABS_Y` and `ABS_RY`) and with default tuning. `param features` gives what the driver knows from the identify reply and the announce.
- **mt76.txt:** every register access, MCU command and bulk packet of one operation, through ruxone-us's `MtIo` and `MtPacket` traits. The recording answered reads by address: `0x84101010` for the EFUSE data window `0x28..0x3b`, 0 for everything else. A module test answers its own reads by the same rule, not by position, so extra polling reads do not matter; it compares the `write`, `mcu`, `packet` and `optional` lines in order. Bit 30 of an address (`0x40000000`, as in `read 0x40000114`) selects the configuration register space (`CFG` in ruxone-us, `MT_VEND_TYPE_CFG` in mt76 and xone). The receiver address is `62:45:bd:00:00:01` and the controller's `02:00:00:00:00:02`.

A new kind of line or a change in meaning raises the format number. `export.py` and the ruxone-us parser refuse a version they do not know.

## Using a case in a module test

Kernel unit tests cannot open files, so `fixtures/export.py` turns cases into a C header or a Rust module. Choose the cases with `--prefix` (repeatable). Each case becomes a list of steps, one per data line, in file order; `desc`, `source`, `param` and `expect` lines become comments, and a test checks an `expect` value itself. Pass `--guard NAME` when a test includes two generated headers. Regenerate the header when the fixtures change; `fixtures/selftest.sh` checks that the output compiles without warnings.

```sh
python3 -I fixtures/export.py c --prefix gip. --prefix input. fixtures/*.txt > ruxone-c-fixtures.h
python3 -I fixtures/export.py rust --prefix gip. fixtures/gip.txt > ruxone_fixtures.rs
```

Each step has `op`, `a`, `b`, `value` and `data`/`len`: for `mcu` `a` is the command, for `write` and `read` `a` is the address and `b` the value, for `pause` `a` is microseconds, for `event` `a`, `b` and `value` are type, code and value; byte lines fill `data`.

### KUnit (C, ruxone-c)

```c
#include <kunit/test.h>
#include "ruxone-c-fixtures.h"

static void gip_led_on_matches(struct kunit *test)
{
        const struct fx_step *want = &fx_gip_led_on.steps[0];
        u8 buf[64];
        int len;

        /* The module's own encoder, with the case's params: client 0, sequence 3, mode 1, brightness 20. */
        len = ruxc_gip_encode_led(buf, sizeof(buf), 0, 3, 1, 20);
        KUNIT_ASSERT_EQ(test, len, (int)want->len);
        KUNIT_EXPECT_MEMEQ(test, buf, want->data, want->len);
}

static struct kunit_case ruxc_fixture_cases[] = {
        KUNIT_CASE(gip_led_on_matches),
        {}
};

static struct kunit_suite ruxc_fixture_suite = {
        .name = "ruxone-c-fixtures",
        .test_cases = ruxc_fixture_cases,
};
kunit_test_suite(ruxc_fixture_suite);
```

For a decode case, feed each `FX_DEVICE` step to the module's parser and compare the input events it reports with the `FX_EVENT` steps. For an mt76 case, give the code a fake I/O that answers reads by the rule above and records the rest, then compare its writes, MCU commands and packets with the case's steps of those kinds.

### Rust (ruxone)

```rust
#[path = "ruxone_fixtures.rs"]
mod fixtures;

#[kunit_tests(ruxone_fixtures)]
mod tests {
    use super::fixtures::{GIP_LED_ON, Op};

    #[test]
    fn gip_led_on_matches() {
        let want = GIP_LED_ON.steps[0];
        assert_eq!(want.op, Op::Host);
        let mut buf = [0u8; 64];
        // The module's own encoder, with the case's params.
        let len = crate::gip::encode_led(&mut buf, 0, 3, 1, 20).unwrap();
        assert_eq!(&buf[..len], want.data);
    }
}
```

`ruxc_gip_encode_led` and `crate::gip::encode_led` stand for each module's own functions. In ruxone-us itself a test reads the text directly (`ruxone_fixtures::parse` and `Case::bytes`, see `reads_a_case_as_a_module_test_would`).
