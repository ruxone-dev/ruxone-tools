#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# export-usb.sh PCAP [FIRST_FRAME] OUT.tsv — tshark export for decode_mt76.py / decode_wlan.py
set -euo pipefail
pcap=$1; first=${2:-0}; out=${3:-/dev/stdout}
tshark -r "$pcap" -Y "frame.number > $first" -T fields -E separator='|' \
  -e frame.number -e frame.time_relative -e usb.urb_type -e usb.transfer_type \
  -e usb.endpoint_address -e usb.bmRequestType -e usb.setup.bRequest -e usb.setup.wValue \
  -e usb.setup.wIndex -e usb.data_len -e usb.capdata -e usb.data_fragment > "$out"
