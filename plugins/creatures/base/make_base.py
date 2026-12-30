#!/usr/bin/env python3
"""Packs the opponents the plugin brings along: creatures.csv and sprites/ to ../src/base.bin.

Each creature is the front of a card as in ../src/card.rs, without a secret text and a
signature. A sprite has 38 x 38 pixels in the colours of its type. Needs Pillow.
"""
import csv
import sys
from pathlib import Path

from PIL import Image

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "export"))
from creatures_export import ALPHABET, SPRITE_SIDE, TYPES  # noqa: E402

# An event that no card has.
EVENT = 0xFFFF
SPARE = bytes(4)


def pack_text(text, size):
    """Characters of 6 bits, the first one in the lowest bits."""
    if len(text) * 6 > size * 8:
        sys.exit(f"too long: {text}")
    bits = sum(ALPHABET.index(c) << 6 * i for i, c in enumerate(text))
    return bits.to_bytes(size, "little")


def pack_sprite(path, colours):
    image = Image.open(path).convert("RGB")
    if image.size != (SPRITE_SIDE, SPRITE_SIDE):
        sys.exit(f"{path.name}: not {SPRITE_SIDE} x {SPRITE_SIDE}")
    raw = image.tobytes()
    pixels = [colours.index(raw[i:i + 3].hex()) for i in range(0, len(raw), 3)]
    return bytes(a << 4 | b for a, b in zip(pixels[::2], pixels[1::2]))


def main():
    names = [name for name, *_ in TYPES]
    out = b""
    with open(HERE / "creatures.csv", newline="", encoding="utf-8") as file:
        for number, row in enumerate(csv.DictReader(file), 1):
            kind = names.index(row["type"])
            out += EVENT.to_bytes(2, "big") + bytes([kind + 1]) + number.to_bytes(2, "big") + SPARE
            out += pack_sprite(HERE / "sprites" / f"{row['sprite']}.png", TYPES[kind][3].split() + ["ffffff"])
            out += pack_text(row["name"], 18)
            out += b"".join(pack_text(row[move], 12) for move in ("strike", "block", "charge"))
    (HERE.parent / "src" / "base.bin").write_bytes(out)


if __name__ == "__main__":
    main()
