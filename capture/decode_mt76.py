#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Decode a tshark field export (|-separated) of the 045e:02fe receiver's USB
traffic into an MT76/xone-level timeline. Fields: frame, time, urb_type,
transfer_type, endpoint, bmRequestType, bRequest, wValue, wIndex, data_len,
capdata, data_fragment."""
import sys

CFG = 1 << 30
REG = {0x0230: "FCE_DMA_ADDR", 0x0234: "FCE_DMA_LEN", 0x0130: "RF_CTRL/RF_PATCH",
       0x9018: "U3DMA_CFG", 0x0800: "FCE_PSE_CTRL", 0x09a0: "TX_CPU_FCE_BASE",
       0x09a4: "TX_CPU_FCE_MAX", 0x09a8: "TX_CPU_FCE_CPU_IDX", 0x09c4: "FCE_PDMA_GLOBAL",
       0x0a6c: "FCE_SKIP_FS", 0x1004: "MAC_SYS_CTRL", 0x1400: "RX_FILTR_CFG",
       0x1114: "BEACON_TIME_CFG", 0x0024: "EFUSE_CTRL", 0x0080: "WLAN_FUN_CTRL",
       0x0148: "WLAN_MTC_CTRL", 0x1000: "MAC_CSR0", 0x0114: "XO_CTRL5", 0x0118: "XO_CTRL6",
       0x0020: "CMB_CTRL", 0x2320: "BBP_AGC8", 0x2324: "BBP_AGC9", 0x0504: "RF_BYPASS_0",
       0x050c: "RF_SETTING_0"}
CMD = {0x00: "FW/PKT", 0x01: "FUN_SET", 0x02: "LOAD_CR", 0x03: "INIT_GAIN(MS)", 0x08: "BURST_WRITE",
       0x10: "LED_MODE", 0x14: "POWER_SAVING", 0x18: "WOW_FEATURE", 0x1e: "SWITCH_CHANNEL",
       0x1f: "CALIBRATION"}
MS = {0x00: "SET_MAC_ADDRESS", 0x01: "ADD_CLIENT", 0x02: "REMOVE_CLIENT", 0x05: "SET_IDLE_TIME",
      0x07: "SET_CHAN_CANDIDATES"}
REQ = {0x01: "DEV_MODE", 0x06: "MULTI_WRITE", 0x07: "MULTI_READ", 0x46: "WRITE_CFG",
       0x47: "READ_CFG", 0x42: "WRITE_FCE", 0x09: "READ_EEPROM"}


def hx(s):
    return bytes.fromhex(s.replace(":", "")) if s else b""


def le32(b, o=0):
    return int.from_bytes(b[o:o + 4], "little")


def reg(addr):
    base = addr & ~CFG
    name = REG.get(base, f"{base:#06x}")
    return ("cfg:" if addr & CFG else "") + name


def mcu(data):
    if len(data) < 8:
        return f"short {data.hex()}"
    info = le32(data)
    cmd = (info >> 20) & 0x7f
    seq = (info >> 16) & 0x0f
    port = (info >> 27) & 7
    ln = info & 0xffff
    p = data[4:4 + ln]
    name = CMD.get(cmd, f"cmd{cmd:#04x}")
    detail = ""
    if port != 2:
        detail = f"port={port} (not MCU)"
    elif cmd == 0x03 and len(p) >= 4:
        detail = f"{MS.get(le32(p), le32(p))} {p[4:].hex()}"
    elif cmd == 0x1e and len(p) >= 20:
        detail = f"channel={p[0]} txrx={p[4:6].hex()} bw={p[16]} power={p[17]:#x} scan={p[18]}"
    elif cmd == 0x08 and len(p) >= 4:
        off = le32(p) - 0x410000
        detail = f"offset={off:#06x} len={len(p) - 4} {p[4:].hex()}"
    elif cmd == 0x00:
        detail = f"len={ln}"
    else:
        detail = p.hex()
    return f"{name} seq={seq} {detail}"


def main(path):
    pending = {}
    rows = [line.rstrip("\n").split("|") for line in open(path)]
    fw_chunks = 0
    for r in rows:
        r += [""] * (12 - len(r))
        frame, t, urb, ttype, ep, rtype, breq, wval, widx, dlen, cap, frag = r[:12]
        t = float(t)
        data = hx(cap) or hx(frag)
        if ttype == "0x02" and urb == "'S'" and rtype == "0x40":
            req = int(breq, 0)
            addr = (int(wval, 0) << 16) | int(widx, 0)
            if req in (0x46,):
                addr |= CFG
            val = le32(data) if len(data) >= 4 else None
            if req == 0x01:
                print(f"{t:9.3f} CTRL DEV_MODE value={int(wval,0):#x}")
            else:
                print(f"{t:9.3f} W {REQ.get(req, hex(req)):11s} {reg(addr):22s} = {val:#010x}" if val is not None else f"{t:9.3f} W {REQ.get(req, hex(req))} {reg(addr)} (no data)")
        elif ttype == "0x02" and rtype == "0xc0" and urb == "'S'":
            req = int(breq, 0)
            addr = (int(wval, 0) << 16) | int(widx, 0) | (CFG if req == 0x47 else 0)
            pending["ctl_in"] = (req, addr)
        elif ttype == "0x02" and urb == "'C'" and ep == "0x80" and "ctl_in" in pending and data:
            req, addr = pending.pop("ctl_in")
            print(f"{t:9.3f} R {REQ.get(req, hex(req)):11s} {reg(addr):22s} -> {le32(data):#010x}")
        elif ttype == "0x03" and ep == "0x04" and urb == "'S'":
            text = mcu(data)
            if text.startswith("FW/PKT") and "len=14336" in text or "len=4112" in text or "len=9132" in text:
                fw_chunks += 1
            print(f"{t:9.3f} OUT {text}")
        elif ttype == "0x03" and ep in ("0x85", "0x84") and urb == "'C'" and data:
            info = le32(data)
            seq = (info >> 16) & 0xf
            evt = (info >> 20) & 0xf
            port = (info >> 27) & 7
            print(f"{t:9.3f} IN{ep[-2:]} port={port} seq={seq} evt={evt:#x} len={len(data)}")
    print(f"# firmware chunks seen: {fw_chunks}", file=sys.stderr)


if __name__ == "__main__":
    main(sys.argv[1])
