# Receiver USB capture analysis

Helpers for USB captures of the `045e:02fe` receiver (for example QEMU's per-device `pcap=` capture, or usbmon). Python tools need only the standard library; run them with `python3 -I`. Captures and decoded output contain MAC addresses, controller serials and session keys: keep them out of Git.

| Tool | Purpose |
| --- | --- |
| `export-usb.sh PCAP [FIRST_FRAME] OUT.tsv` | tshark field export in the column order the decoders expect. |
| `decode_mt76.py OUT.tsv` | MT76-level timeline: named register reads/writes (CFG vs plain), DEV_MODE, MCU commands with sequence numbers and decoded payloads (switch channel, burst writes with offsets, Microsoft INIT_GAIN sub-commands), firmware replies. |
| `decode_wlan.py OUT.tsv` | 802.11 frames inside the USB traffic (RX and TX) and GIP packets inside QoS data (command names, options, sequence, chunk offsets). MACs are shortened to their first three bytes. |
| `tsv_to_replay.py OUT.tsv T0 T1 > script.replay` | Turns the host register writes and MCU commands between T0 and T1 seconds into a `ruxone-dev replay` script. |

Caveats: the decoders are heuristics written for `02fe` captures; unknown commands print raw hex. Check against the raw pcap before relying on a decoded value.
