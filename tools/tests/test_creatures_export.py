"""Tests of plugins/creatures/export/creatures_export.py with made-up creatures."""

import re
import struct
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "plugins/creatures/export"))

import creatures_export as ce  # noqa: E402


def pack_text(text, size):
    value = sum(ce.ALPHABET.index(c) << 6 * i for i, c in enumerate(text))
    return value.to_bytes(size, "little")


def record(number, name="Null-Pointer 7", kind=3, source=ce.FROM_TAG, secret=b"<b>hi</b>", at=1798500000, form=3,
           giver=0xA1B2C3):
    payload = struct.pack(">HBHI", 0x40C3, kind, number, 0) + bytes([0x1F]) * 722 + pack_text(name, 18)
    payload += b"".join(pack_text(t, 12) for t in ("Segfault", "", "Overclock"))
    payload = (payload + secret.ljust(24, b"\0")).ljust(ce.PAYLOAD_LEN, b"\0")
    head = ce.RECORD_HEAD.pack(form, 0x40C3, number, kind, 0, 1, 1, number, at, 2, 0, 0)
    body = b"tag data" + ce.CARD_TYPE + payload + b"\xfe" if source == ce.FROM_TAG else payload
    if source == ce.FROM_PAYLOAD and form > 2:
        body = giver.to_bytes(3, "little") + body
    return head + bytes(ce.RECORD_FORMATS[form]) + bytes([source]) + body


def pack(generation, records):
    out = ce.PACK_MAGIC + bytes([ce.PACK_FORMAT, len(records)]) + struct.pack("<I", generation)
    out += struct.pack("<I", ce.checksum(out))
    for slot, data in enumerate(records):
        out = out.ljust(ce.PACK_HEADER + slot * ce.SLOT_LEN, b"\0")
        out += struct.pack("<HI", len(data), ce.checksum(data)) + data
    return out


def test_reads_scanned_and_traded_creatures_in_the_order_of_finds(tmp_path):
    (tmp_path / "p01a.bin").write_bytes(pack(1, [record(1)]))
    (tmp_path / "p00b.bin").write_bytes(pack(4, [record(3, source=ce.FROM_PAYLOAD, at=0), record(2)]))
    (tmp_path / "other.txt").write_text("x")
    creatures, damaged = ce.read_journal(ce.read_folder(tmp_path))
    assert ([c["number"] for c in creatures], damaged) == ([1, 2, 3], 0)
    first = creatures[0]
    assert (first["name"], first["traits"]) == ("Null-Pointer 7", ["Segfault", "Overclock"])
    assert (first["event"], first["card"], first["secret"]) == ("40C3", "0001", "<b>hi</b>")
    assert creatures[2]["found"] is None


@pytest.mark.parametrize("form", [2, 3])
def test_both_formats_give_the_same_creature(form):
    first = ce.read_record(record(1))
    assert ce.read_record(record(1, form=form)) == first
    assert (first["signature"], first["traded"]) == ("signed", "")
    traded = ce.read_record(record(1, source=ce.FROM_PAYLOAD, form=form))
    badge = {2: ce.UNKNOWN_BADGE, 3: "A1B2C3"}[form]
    assert (traded["signature"], traded["traded"]) == ("", badge)
    assert {**traded, "signature": "signed", "traded": ""} == first


def test_a_pack_with_both_formats(tmp_path):
    (tmp_path / "p00a.bin").write_bytes(pack(1, [record(1, form=2), record(2, form=3)]))
    creatures, damaged = ce.read_journal(ce.read_folder(tmp_path))
    assert ([c["number"] for c in creatures], damaged) == ([1, 2], 0)
    assert ce.read_record(b"") is None
    assert ce.read_record(b"\x04" + record(1)[1:]) is None


def test_only_scanned_cards_have_the_seal():
    scanned, traded = record(1), record(2, source=ce.FROM_PAYLOAD)
    page = ce.page([ce.read_record(scanned)], "x")
    assert "Signed" in page and "Traded" not in page and "copies" not in page
    page = ce.page([ce.read_record(traded)], "x")
    assert "Signed" not in page and "Traded, A1B2C3" in page and "1 of them traded copies" in page
    unknown = ce.read_record(record(2, source=ce.FROM_PAYLOAD, giver=0))
    assert unknown["traded"] == ce.UNKNOWN_BADGE


def test_the_newest_complete_version_of_a_pack_counts(tmp_path):
    (tmp_path / "p00a.bin").write_bytes(pack(7, [record(1), record(2)]))
    (tmp_path / "p00b.bin").write_bytes(pack(8, [record(1), record(2), record(3)])[:1500])
    creatures, damaged = ce.read_journal(ce.read_folder(tmp_path))
    assert ([c["number"] for c in creatures], damaged) == ([1, 2], 0)


def test_a_damaged_record_loses_only_itself(tmp_path):
    data = bytearray(pack(1, [record(1), record(2), record(3)]))
    data[ce.PACK_HEADER + ce.SLOT_LEN + 100] ^= 1
    (tmp_path / "p00a.bin").write_bytes(data)
    creatures, damaged = ce.read_journal(ce.read_folder(tmp_path))
    assert ([c["number"] for c in creatures], damaged) == ([1, 3], 1)


@pytest.mark.parametrize("length", [0, 5, 12, 17, 40, 900])
def test_cut_files_do_not_fail(tmp_path, length):
    (tmp_path / "p00a.bin").write_bytes(pack(1, [record(1)])[:length])
    assert ce.read_journal(ce.read_folder(tmp_path))[0] == []


def test_the_page_escapes_the_texts_of_cards():
    page = ce.page([ce.read_record(record(1))], "A & @CARDS@")
    assert "<h1>A &amp; @CARDS@</h1>" in page
    assert "&lt;b&gt;hi&lt;/b&gt;" in page and "<b>" not in page


def test_palettes_are_those_of_the_plugin():
    source = (ROOT / "plugins/creatures/src/sprite.rs").read_text()
    table = source.split("const PALETTES")[1].split("\n];")[0]
    colours = re.findall(r"0x([0-9a-f]{6})\b", table)
    assert colours == [c for t in ce.TYPES for c in t[3].split()]


def test_table(tmp_path):
    out = tmp_path / "cards.csv"
    ce.write_csv(out, [ce.read_record(record(1))])
    text = out.read_text(encoding="utf-8-sig")
    assert "1,Null-Pointer 7,CYBER,40C3,0001,Segfault,Overclock,," in text
    assert text.rstrip().endswith("signed,yes,<b>hi</b>,")
    ce.write_csv(out, [ce.read_record(record(1, source=ce.FROM_PAYLOAD))])
    assert out.read_text(encoding="utf-8-sig").rstrip().endswith("2,,yes,<b>hi</b>,A1B2C3")


class FakePort:
    """Answers like the serial shell of the badge, with log lines in between."""

    def __init__(self, files, breaks=0):
        self.files, self.breaks, self.out, self.sent = files, breaks, b"", []

    in_waiting = property(lambda self: len(self.out))

    def reset_input_buffer(self):
        self.out = b""

    def write(self, line):
        command = line.decode().strip()
        self.sent.append(command)
        self.out = line + b"[D][SERIAL] Executing: X\r\n"
        if command == "VERSION":
            self.out += b"Firmware: 0.9.5\r\n"
        elif command.startswith("AUTH "):
            self.out += b"OK: Authenticated\r\n" if command == "AUTH 1234" else b"ERR wrong\r\n"
        elif command.startswith("VFAT CD "):
            self.out += command[8:].encode() + b"\r\n"
        elif command == "VFAT LIST":
            self.out += b"".join(b"%d  %s\r\n" % (len(d), n.encode()) for n, d in self.files.items())
        elif command.startswith("VFAT GET "):
            data = self.files[command[9:]]
            crc = ce.zlib.crc32(data)
            if self.breaks:
                self.breaks -= 1
                data = b"[I] log" + data[7:]
            self.out += data + b"\r\nOK %d %08x\r\n" % (len(data), crc)

    def read(self, count):
        data, self.out = self.out[:count], self.out[count:]
        return data


def test_reads_from_a_badge_and_repeats_a_disturbed_file(monkeypatch):
    monkeypatch.setattr(ce, "LIST_S", 0.05)
    files = {"p00a.bin": pack(1, [record(1), record(2)]), "p01b.bin": pack(2, [record(3)])}
    port = FakePort({**files, "other.txt": b"OK 5 00000000\r\n"}, breaks=1)
    assert ce.read_port(port, lambda: "1234") == files
    assert port.sent[:2] == ["VERSION", "AUTH 1234"] and port.sent[-1] == "VFAT CD /"
    assert port.sent.count("VFAT GET p00a.bin") == 2


def test_the_pin_goes_only_to_a_badge(monkeypatch):
    port = FakePort({})
    monkeypatch.setattr(ce, "shell", lambda *a: (b"", None))
    with pytest.raises(SystemExit, match="no CDC Badge"):
        ce.read_port(port, lambda: pytest.fail("asked for the PIN"))


def test_a_wrong_pin_is_sent_once():
    port = FakePort({})
    with pytest.raises(SystemExit, match="refused"):
        ce.read_port(port, lambda: "0")
    assert port.sent == ["VERSION", "AUTH 0"]
