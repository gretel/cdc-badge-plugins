#!/usr/bin/env python3
"""Export the journal of the plugin Creatures as one HTML page.

Reads the journal from a badge on USB, or from a folder with a copy of its files
(data/creatures on the USB drive of the badge), and writes a page with all cards
that works offline. Nothing on the badge is changed.

    python creatures_export.py
    python creatures_export.py --save backup/ --csv cards.csv
    python creatures_export.py backup/ --out cards.html

The badge PIN comes from $BADGE_PIN, else from a prompt.

Needs Python 3.9 or newer, and pyserial to read from a badge.
"""

import argparse
import base64
import csv
import datetime
import getpass
import html
import os
import re
import struct
import sys
import time
import zlib
from collections import Counter
from pathlib import Path

# Pack file and record, see ../src/pack.rs and ../src/store.rs.
PACK_MAGIC = b"CP"
PACK_FORMAT = 1
PACK_LEN = 2 * 4096
PACK_HEADER = 12
SLOTS = 7
SLOT_LEN = (PACK_LEN - PACK_HEADER) // SLOTS
SLOT_HEAD = 6
RECORD_HEAD = struct.Struct("<BHHBBBBHqHHH")
# Bytes between the head and the source for each format: progress, or day of the last
# daily battle, progress, genes and fingerprint. Version 0.1.0 wrote format 2.
RECORD_FORMATS = {2: 6, 3: 2 + 6 + 4 + 8}
FROM_PAYLOAD, FROM_TAG = 0, 1
# The badge that gave a copy, in front of the payload from format 3 on.
GIVER_LEN = 3
UNKNOWN_BADGE = "unknown badge"
PACK_NAME = re.compile(r"p(\d\d)[ab]\.bin")
SIGNATURE = {0: "not checked", 1: "signed", 2: "not signed"}

# Card payload, see ../src/card.rs.
CARD_TYPE = b"mysteryhack.com:cc1"
PAYLOAD_LEN = 858
SPRITE_AT = 9
SPRITE_SIDE = 38
NAME = slice(731, 749)
TRAITS = (slice(749, 761), slice(761, 773), slice(773, 785))
SECRET = slice(785, 809)
ALPHABET = " ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-"

# Product name of the badge on USB.
BADGE_PRODUCT = "BadgeV1"
SERIAL_BAUD = 115200
BADGE_FOLDER = "/data/creatures"
# Time for the list of files, and tries for each one.
LIST_S = 1.5
READ_TRIES = 3

# Type names, colours and palettes: https://codeberg.org/Mysteryhack/creature-code
# (extras/types.json), MIT, Copyright (c) 2026 Mysteryhack, license text in
# ../README.md. Colour 15 is white in every palette.
TYPES = [
    ("Default", "#d86830", "#ffffff",
     "1f1723 3c2f52 b22741 4656a5 f5464c d86830 8c7f90 4995f3 3ec54b f09548 bcb0b3 f79c88 72deeb b4e656 efd081"),
    ("Blueprint", "#6d81ff", "#ffffff",
     "53437f 2c6f99 8e586f 00bcaa 9968e2 6d81ff ff5470 c48f9e a89fcc be9bff ff9b71 7fceff ff9bb6 ffd9ae ffd9e8"),
    ("CYBER", "#ffff04", "#000000",
     "000000 00007e 0000ff 7e0000 7e007e 047e00 fe0000 047e7e fe00ff 7e7e00 7e7e7e 06ff04 06ffff bebebe ffff04"),
    ("Nature", "#55a058", "#ffffff",
     "232228 284261 1e7453 754d45 5f5854 2485a6 c65046 55a058 878573 54bad2 a1bf41 e6928a b8b095 e3c054 c3d5c7"),
    ("Fossil", "#b97a60", "#ffffff",
     "4b3d44 774251 4e5463 645355 9c524e 846d59 5b7d73 7d7b62 8c7c79 b97a60 a88a5e 8e9f7d aaa25d a99c8d cca87b"),
    ("Ghost", "#ababab", "#000000",
     "000000 181818 282828 383838 474747 565656 646464 717171 7e7e7e 8c8c8c 9b9b9b ababab bdbdbd d1d1d1 e7e7e7"),
    ("Daemon", "#602288", "#ffffff",
     "00033c 602288 003884 2a2e79 005260 b10585 ff004e ac29ce 009d4a 008ac5 4e6ea8 ff5cff 0aff52 00f7ff add4fa"),
    ("Fairy", "#b0a9e4", "#000000",
     "28282e 6c5671 87a889 f98284 b0a9e4 dea38b accce4 feaae4 d9c8bf ffc384 b0eb93 b3e3da e9f59d ffe6c6 fff7a0"),
]


def checksum(data):
    """FNV-1a."""
    value = 0x811C9DC5
    for byte in data:
        value = (value ^ byte) * 0x01000193 & 0xFFFFFFFF
    return value


def unpack_text(field):
    """Text of 6-bit characters, the first one in the lowest bits."""
    value = int.from_bytes(field, "little")
    chars = (ALPHABET[value >> 6 * i & 63] for i in range(len(field) * 8 // 6))
    return "".join(chars).strip()


def read_record(record):
    """Creature of a record, None for one in another format."""
    source_at = RECORD_HEAD.size + RECORD_FORMATS.get(record[0] if record else 0, len(record))
    if source_at >= len(record):
        return None
    (form, event, card, kind, _team, favourite, signature, number, first_scan, scans, _won,
     _lost) = RECORD_HEAD.unpack_from(record)
    source, body = record[source_at], record[source_at + 1:]
    traded = ""
    if source == FROM_TAG:
        at = body.find(CARD_TYPE)
        body = body[at + len(CARD_TYPE):] if at >= 0 else b""
    else:
        giver = 0
        if form > 2:
            giver, body = int.from_bytes(body[:GIVER_LEN], "little"), body[GIVER_LEN:]
        traded = f"{giver:06X}" if giver else UNKNOWN_BADGE
    payload = body[:PAYLOAD_LEN]
    if len(payload) < PAYLOAD_LEN or not 1 <= kind <= len(TYPES):
        return None
    return {
        "number": number,
        "name": unpack_text(payload[NAME]),
        "kind": kind - 1,
        "event": f"{event:04X}",
        "card": f"{card:04X}",
        "traits": [t for t in (unpack_text(payload[field]) for field in TRAITS) if t],
        "found": datetime.datetime.fromtimestamp(first_scan) if first_scan > 0 else None,
        "scans": scans,
        "signature": "" if traded else SIGNATURE.get(signature, SIGNATURE[0]),
        "traded": traded,
        "favourite": favourite == 1,
        "secret": payload[SECRET].rstrip(b"\0").decode("utf-8", "replace").strip(),
        "sprite": payload[SPRITE_AT:SPRITE_AT + SPRITE_SIDE ** 2 // 2],
    }


def read_pack(data):
    """(complete, generation), creatures and number of damaged records."""
    head = data[:PACK_HEADER]
    if len(head) < PACK_HEADER or head[:3] != PACK_MAGIC + bytes([PACK_FORMAT]) \
            or checksum(head[:8]) != int.from_bytes(head[8:], "little"):
        return (False, 0), [], 0
    count = head[3]
    creatures = []
    for slot in range(min(count, SLOTS)):
        start = PACK_HEADER + slot * SLOT_LEN
        length, expected = struct.unpack("<HI", data[start:start + SLOT_HEAD].ljust(SLOT_HEAD, b"\0"))
        record = data[start + SLOT_HEAD:start + SLOT_HEAD + length]
        creature = read_record(record) if checksum(record) == expected else None
        if creature:
            creatures.append(creature)
    generation = int.from_bytes(head[4:8], "little")
    return (len(creatures) == count, generation), creatures, count - len(creatures)


def read_folder(folder):
    """Pack files of a folder by name."""
    return {path.name: path.read_bytes() for path in Path(folder).iterdir() if PACK_NAME.fullmatch(path.name)}


def shell(port, command, done, timeout=5.0):
    """Runs a command of the badge and returns the reply and the match of `done`
    in it, None after `timeout` seconds."""
    port.reset_input_buffer()
    port.write(command.encode() + b"\r\n")
    reply = b""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        reply += port.read(max(1, port.in_waiting))
        match = re.search(done, reply, re.MULTILINE)
        if match:
            return reply, match
    return reply, None


def file_of_reply(reply, end):
    """File in the reply of VFAT GET, whose last line has its size and CRC-32.
    None when the checksum does not fit."""
    size, crc = int(end[1]), int(end[2], 16)
    data = reply[:end.start()]
    # Between the file and the last line there can be a line break.
    for stop in range(len(data), max(size, len(data) - 3) - 1, -1):
        if zlib.crc32(data[stop - size:stop]) == crc:
            return data[stop - size:stop]
    return None


def read_port(port, pin):
    """Pack files of the badge on an open serial port by name."""
    if not shell(port, "VERSION", rb"^Firmware: .*$")[1]:
        sys.exit("no CDC Badge answers on this port")
    answer = shell(port, f"AUTH {pin()}", rb"^(OK|ERR).*$")[1]
    if not answer or answer[1] != b"OK":
        sys.exit("the badge refused the PIN")
    try:
        if not shell(port, f"VFAT CD {BADGE_FOLDER}", rb"^/data/creatures\s*$")[1]:
            sys.exit("the badge has no journal of the plugin Creatures")
        # The list has no last line: read until the badge is quiet.
        listing = shell(port, "VFAT LIST", rb"(?!)", LIST_S)[0].decode("utf-8", "replace")
        files = {}
        for name in re.findall(r"^\s*\d+\s+(\S+)\s*$", listing, re.MULTILINE):
            if PACK_NAME.fullmatch(name):
                files[name] = read_file(port, name)
        return files
    finally:
        shell(port, "VFAT CD /", rb"^/\s*$", 1.0)


def read_file(port, name):
    for _ in range(READ_TRIES):
        reply, end = shell(port, f"VFAT GET {name}", rb"OK (\d+) ([0-9a-fA-F]{8})\r?\n")
        data = file_of_reply(reply, end) if end else None
        if data is not None:
            return data
    sys.exit(f"{name} could not be read, try again")


def read_badge(device):
    """Pack files of a badge on USB by name."""
    try:
        import serial
        from serial.tools import list_ports
    except ImportError:
        sys.exit("reading from a badge needs pyserial: pip install pyserial")

    if not device:
        ports = [p.device for p in list_ports.comports() if BADGE_PRODUCT in (p.product or "")]
        if len(ports) != 1:
            sys.exit(f"{len(ports)} badges found on USB, name the port with --port or a folder with a copy")
        device = ports[0]
    try:
        with serial.Serial(device, SERIAL_BAUD, timeout=0.1) as port:
            return read_port(port, lambda: os.environ.get("BADGE_PIN") or getpass.getpass("Badge PIN: "))
    except serial.SerialException as e:
        sys.exit(f"{device}: {e}")


def read_journal(files):
    """All creatures of the pack files in the order of the finds, and the number
    of damaged ones."""
    packs = {}
    for name, data in files.items():
        packs.setdefault(PACK_NAME.fullmatch(name)[1], []).append(read_pack(data))
    creatures, damaged = [], 0
    for versions in packs.values():
        _, found, lost = max(versions, key=lambda version: version[0])
        creatures += found
        damaged += lost
    return sorted(creatures, key=lambda c: c["number"]), damaged


def png(creature):
    """The sprite as a PNG with 16 colours."""
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    palette = bytes.fromhex(TYPES[creature["kind"]][3] + "ffffff")
    row = SPRITE_SIDE // 2
    sprite = creature["sprite"]
    rows = b"".join(b"\0" + sprite[i:i + row] for i in range(0, len(sprite), row))
    size = struct.pack(">IIBBBBB", SPRITE_SIDE, SPRITE_SIDE, 4, 3, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", size) + chunk(b"PLTE", palette)
            + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))


def found_text(creature):
    return creature["found"].strftime("%Y-%m-%d %H:%M") if creature["found"] else "no date"


def card_html(creature):
    kind, colour, ink, _ = TYPES[creature["kind"]]
    name = html.escape(creature["name"])
    search = " ".join([creature["name"], kind, creature["event"], creature["card"], *creature["traits"],
                       "traded " + creature["traded"] if creature["traded"] else ""])
    traits = "".join(f"<li>{html.escape(t)}</li>" for t in creature["traits"])
    note, found, scans = "", "Found", f"<dt>Scans</dt><dd>{creature['scans']}</dd>"
    if creature["traded"]:
        note = f'<span class="m">&#8644; Traded, {creature["traded"]}</span>'
        found, scans = "Traded", ""
    elif creature["signature"] == SIGNATURE[1]:
        note = '<span class="m">&#10003; Signed</span>'
    else:
        note = f", {creature['signature']}"
    heart = ' <span title="favourite">&#9829;</span>' if creature["favourite"] else ""
    secret = ""
    if creature["secret"]:
        secret = f"<details><summary>Secret text</summary><p>{html.escape(creature['secret'])}</p></details>"
    return f"""<article style="--t:{colour};--i:{ink}" data-n="{creature['number']}" data-a="{name.lower()}" \
data-k="{kind}" data-e="{creature['event']}" data-f="{html.escape(search.lower())}">
<header><h2>{name}{heart}</h2><span>{creature['number']:03}</span></header>
<img alt="Picture of {name}" width="38" height="38" src="data:image/png;base64,{base64.b64encode(png(creature)).decode()}">
<p class="k">{kind}{note}</p>
<ul>{traits}</ul>
<dl><dt>{found}</dt><dd>{found_text(creature)}</dd><dt>Event</dt><dd>{creature['event']}</dd>\
<dt>Card</dt><dd>{creature['card']}</dd>{scans}</dl>{secret}
</article>
"""


def options(values):
    return "".join(f'<option value="{v}">{v} ({n})</option>' for v, n in Counter(values).most_common())


def page(creatures, title):
    events = [c["event"] for c in creatures]
    traded = sum(1 for c in creatures if c["traded"])
    copies = f", {traded} of them traded copies" if traded else ""
    fields = {
        "@TITLE@": html.escape(title),
        "@COUNT@": f"{len(creatures)} cards from {len(set(events))} events, collected with the CDC Badge{copies}",
        "@KINDS@": options(TYPES[c["kind"]][0] for c in creatures),
        "@EVENTS@": options(events),
        "@CARDS@": "".join(card_html(c) for c in creatures),
    }
    return re.sub("@[A-Z]+@", lambda m: fields[m[0]], PAGE)


def write_csv(path, creatures):
    # The byte order mark lets Excel read the file as UTF-8.
    with open(path, "w", newline="", encoding="utf-8-sig") as file:
        out = csv.writer(file)
        out.writerow(["number", "name", "type", "event", "card", "trait 1", "trait 2", "trait 3",
                      "found", "scans", "signature", "favourite", "secret text", "traded by badge"])
        for c in creatures:
            traits = (c["traits"] + [""] * 3)[:3]
            out.writerow([c["number"], c["name"], TYPES[c["kind"]][0], c["event"], c["card"], *traits,
                          found_text(c), c["scans"], c["signature"], "yes" if c["favourite"] else "", c["secret"],
                          c["traded"]])


PAGE = """<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>@TITLE@</title>
<style>
:root{color-scheme:light dark;--bg:#e9ecef;--card:#fff;--fg:#17191d;--soft:#5b616b;--line:#cfd4da}
@media(prefers-color-scheme:dark){:root{--bg:#1c1f26;--card:#292d36;--fg:#eef0f3;--soft:#a5acb8;--line:#424854}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--fg);font:16px/1.45 system-ui,sans-serif}
.top{padding:28px clamp(16px,4vw,48px) 12px}
h1{margin:0;font-size:clamp(1.8rem,4vw,2.8rem);line-height:1.1}
.top p{margin:6px 0 0;color:var(--soft)}
form{position:sticky;top:0;z-index:1;display:flex;flex-wrap:wrap;gap:10px;padding:12px clamp(16px,4vw,48px);\
background:var(--bg);border-bottom:1px solid var(--line)}
input,select{font:inherit;color:inherit;background:var(--card);border:1px solid var(--line);border-radius:8px;\
padding:8px 10px;min-width:0}
input{flex:1 1 200px}
:focus-visible{outline:3px solid #4995f3;outline-offset:2px}
output{align-self:center;color:var(--soft)}
main{display:grid;grid-template-columns:repeat(auto-fill,minmax(220px,1fr));gap:18px;\
padding:20px clamp(16px,4vw,48px) 60px}
article{background:var(--card);border:3px solid var(--t);border-radius:14px;overflow:hidden;display:flex;\
flex-direction:column}
article[hidden]{display:none}
article header{background:var(--t);color:var(--i);display:flex;justify-content:space-between;\
align-items:baseline;gap:8px;padding:6px 12px 8px}
h2{margin:0;font-size:1.05rem;line-height:1.25;overflow-wrap:anywhere}
img{width:100%;height:auto;aspect-ratio:1;image-rendering:pixelated;display:block;background:#fff}
.k{margin:10px 12px 0;font-weight:600}
.m{float:right;font-weight:400;font-size:.88rem;border:1px solid var(--line);border-radius:99px;padding:1px 10px}
ul{list-style:none;margin:6px 12px 10px;padding:0;display:flex;flex-wrap:wrap;gap:6px}
li{border:1px solid var(--line);border-radius:99px;padding:1px 10px;font-size:.88rem}
dl{display:grid;grid-template-columns:auto 1fr;gap:1px 12px;margin:auto 12px 12px;padding-top:8px;\
border-top:1px solid var(--line);font-size:.88rem}
dt{color:var(--soft)}
dd{margin:0}
details{margin:0 12px 12px;font-size:.88rem}
summary{cursor:pointer}
details p{margin:4px 0 0;overflow-wrap:anywhere}
footer{padding:0 clamp(16px,4vw,48px) 40px;color:var(--soft);font-size:.9rem}
@media print{form{display:none}article{break-inside:avoid}}
</style></head><body>
<div class="top"><h1>@TITLE@</h1><p>@COUNT@</p></div>
<form onsubmit="return false">
<input id="q" type="search" placeholder="Name, trait, card or badge" aria-label="Search">
<select id="k" aria-label="Type"><option value="">All types</option>@KINDS@</select>
<select id="e" aria-label="Event"><option value="">All events</option>@EVENTS@</select>
<select id="s" aria-label="Sort"><option value="n">Oldest find first</option><option value="r">Newest first</option>\
<option value="a">By name</option><option value="k">By type</option></select><output id="n"></output></form>
<main>
@CARDS@</main>
<footer>Cards and pictures: MysteryHack and the inventors of the creatures, creaturecards.de</footer>
<script>
const $ = id => document.getElementById(id), main = document.querySelector("main"), cards = [...main.children];
const byNumber = (a, b) => a.dataset.n - b.dataset.n;
const orders = {
  n: byNumber,
  r: (a, b) => byNumber(b, a),
  a: (a, b) => a.dataset.a.localeCompare(b.dataset.a),
  k: (a, b) => a.dataset.k.localeCompare(b.dataset.k) || byNumber(a, b),
};
function update() {
  const text = $("q").value.toLowerCase().trim(), kind = $("k").value, event = $("e").value;
  let shown = 0;
  for (const card of cards) {
    const d = card.dataset;
    card.hidden = !(d.f.includes(text) && (!kind || d.k === kind) && (!event || d.e === event));
    shown += !card.hidden;
  }
  main.append(...[...cards].sort(orders[$("s").value]));
  $("n").textContent = `${shown} of ${cards.length}`;
}
document.querySelector("form").addEventListener("input", update);
update();
</script></body></html>
"""


def main():
    parser = argparse.ArgumentParser(description="Export the journal of the plugin Creatures as one HTML page.")
    parser.add_argument("folder", type=Path, nargs="?", help="folder with a copy of the files; without it a badge on USB is read")
    parser.add_argument("--port", help="serial port of the badge, found by itself without it")
    parser.add_argument("--save", type=Path, metavar="FOLDER", help="also keep a copy of the files")
    parser.add_argument("--out", type=Path, default=Path("creatures.html"), help="page to write (creatures.html)")
    parser.add_argument("--csv", type=Path, help="also write a table")
    parser.add_argument("--title", default="My creatures")
    args = parser.parse_args()
    if args.folder and not args.folder.is_dir():
        parser.error(f"{args.folder} is no folder")
    files = read_folder(args.folder) if args.folder else read_badge(args.port)
    if args.save:
        args.save.mkdir(parents=True, exist_ok=True)
        for name, data in files.items():
            (args.save / name).write_bytes(data)
    creatures, damaged = read_journal(files)
    if damaged:
        print(f"{damaged} damaged entries left out", file=sys.stderr)
    if not creatures:
        sys.exit("the journal is empty")
    args.out.write_text(page(creatures, args.title), encoding="utf-8")
    if args.csv:
        write_csv(args.csv, creatures)
    print(f"{len(creatures)} creatures written to {args.out}")


if __name__ == "__main__":
    main()
