#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Decode 802.11 frames and GIP packets carried in the receiver's USB traffic
(tshark |-export, same columns as decode_mt76.py). MACs are shortened."""
import sys
def hx(s): return bytes.fromhex(s.replace(":", "")) if s else b""
def le32(b, o=0): return int.from_bytes(b[o:o+4], "little")
def mac(b): return b[:3].hex(":") + ":.." 
FT = {0x00: "assoc-req", 0x10: "assoc-resp", 0x40: "probe-req", 0x50: "probe-resp", 0x80: "beacon",
      0xa0: "disassoc", 0xb0: "auth", 0x70: "MS-reserved", 0x88: "qos-data", 0xc8: "qos-null", 0x48: "null"}
GIP = {0x01: "ACK", 0x02: "ANNOUNCE", 0x03: "STATUS", 0x04: "IDENTIFY", 0x05: "POWER", 0x06: "AUTH",
       0x07: "VKEY", 0x0a: "LED", 0x0c: "FIRMWARE", 0x1e: "EXTENDED", 0x20: "INPUT", 0x09: "RUMBLE"}
def varint(b, o):
    v = s = 0
    while o < len(b):
        c = b[o]; o += 1; v |= (c & 0x7f) << s; s += 7
        if not c & 0x80: break
    return v, o
def gip(p):
    out = []; o = 0
    while o + 3 < len(p) and len(out) < 6:
        cmd, opt, seq = p[o], p[o+1], p[o+2]
        ln, o2 = varint(p, o + 3)
        chunk = ""
        if opt & 0x80:
            off, o2 = varint(p, o2); chunk = f" chunk@{off}"
        body = p[o2:o2+ln]
        out.append(f"{GIP.get(cmd, hex(cmd))} opt={opt:#04x} seq={seq} len={ln}{chunk} {body[:24].hex()}")
        o = o2 + ln
    return "; ".join(out)
def frame(f):
    if len(f) < 24: return f"short {f.hex()}"
    fc = int.from_bytes(f[:2], "little"); kind = fc & 0xfc
    a1, a2 = mac(f[4:10]), mac(f[10:16])
    name = FT.get(kind, hex(kind))
    if fc & 0x4000: name += "+prot"
    hdr = 26 if kind & 0x80 and kind & 0x08 else 24
    body = f[hdr:]
    s = f"{name} {a2}->{a1}"
    if kind == 0x88 and not fc & 0x4000:
        s += " GIP[" + gip(body.lstrip(b"") if True else body) + "]"
    elif kind == 0x70:
        s += f" body={body[:16].hex()}"
    elif kind in (0x00, 0x10):
        s += f" body={body[:12].hex()}"
    return s
def main(path):
    for line in open(path):
        r = line.rstrip("\n").split("|"); r += [""] * (12 - len(r))
        _, t, urb, tt, ep, rt, *_rest = r[:12]
        data = hx(r[10]) or hx(r[11]); t = float(t)
        if tt != "0x03" or len(data) < 8: continue
        info = le32(data); port = (info >> 27) & 7
        if ep in ("0x84", "0x85") and urb == "'C'":
            evt = (info >> 20) & 0xf; seq = (info >> 16) & 0xf
            if port == 0 or (port == 1 and evt == 0xc and seq != 1):
                p = data[4:]
                if port == 1: p = p[4:] if False else p
                rx = p[:32] if port == 0 else p[:32]
                ctl = le32(rx, 4); flen = (ctl >> 16) & 0x3fff; pad = 2 if le32(rx) & (1 << 14) else 0
                f = p[32:]
                if pad and len(f) > 26: f = f[:24 + (2 if (le32(f,0)&0xfc)==0x88 else 0)] + f[24+(2 if (le32(f,0)&0xfc)==0x88 else 0)+pad:]
                print(f"{t:9.3f} RX wcid={ctl & 0xff} {frame(f[:flen])}")
            elif port == 1 and evt not in (0,):
                print(f"{t:9.3f} RX event {evt:#x} len={len(data)} {data[4:20].hex()}")
        elif ep == "0x04" and urb == "'S'":
            cmd = (info >> 20) & 0x7f
            if port == 0:   # send_wlan: TXWI + frame
                txwi = data[4:24]; f = data[24:24 + int.from_bytes(txwi[6:8], "little")]
                print(f"{t:9.3f} TX wlan wcid={txwi[5]:#04x} {frame(f)}")
            elif port == 2 and cmd == 0 and len(data) > 60 and data[4:6] == b"\x00\x00":
                q = data[4:]; txwi = q[8:28]; fl = int.from_bytes(txwi[6:8], "little")
                f = q[28:]
                kind = f[0] & 0xfc
                if kind == 0x88: f = f[:26] + f[28:]
                print(f"{t:9.3f} TX pkt slot={q[3]} queue={q[2]} {frame(f[:fl])}")
if __name__ == "__main__": main(sys.argv[1])
