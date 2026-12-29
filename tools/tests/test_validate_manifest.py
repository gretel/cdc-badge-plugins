"""Tests for the manifest and --wasm checks of tools/validate_manifest.py.

Run from the repo root: python3 -m unittest discover -s tools/tests
"""

import re
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import validate_manifest as vm  # noqa: E402

HEADER = b"\0asm\x01\0\0\0"


def section(section_id: int, body: bytes) -> bytes:
    return bytes([section_id, len(body)]) + body


def defined_memory(pages: int) -> bytes:
    # One memory with a maximum; the initial page count is a two-byte LEB128.
    return HEADER + section(5, bytes([1, 1, 0x80 | (pages & 0x7F), pages >> 7, 0x80, 0x01]))


def imported_memory(pages: int) -> bytes:
    func = b"\x03cdc\x01f\x00\x00"
    table = b"\x03cdc\x01t\x01\x70\x01\x01\x02"
    memory = b"\x03cdc\x01m\x02\x00" + bytes([pages])
    return HEADER + section(1, b"\x01\x60\x00\x00") + section(2, b"\x03" + func + table + memory)


class WasmMemoryTest(unittest.TestCase):
    def test_initial_pages_from_memory_section(self):
        self.assertEqual(vm.wasm_initial_memory_pages(defined_memory(17)), 17)
        self.assertEqual(vm.wasm_initial_memory_pages(defined_memory(200)), 200)

    def test_initial_pages_from_imported_memory(self):
        self.assertEqual(vm.wasm_initial_memory_pages(imported_memory(3)), 3)

    def test_cap_rounds_up_to_whole_pages(self):
        vm.check_wasm_memory({"linear_memory_kb": 65}, defined_memory(2))
        vm.check_wasm_memory({}, defined_memory(1))
        with self.assertRaises(vm.ManifestError):
            vm.check_wasm_memory({}, defined_memory(2))
        with self.assertRaises(vm.ManifestError):
            vm.check_wasm_memory({"linear_memory_kb": 1024}, defined_memory(17))


class IconTest(unittest.TestCase):
    BITMAP = "0123456789abcdefABCDEF" + "0" * 42

    def test_valid_icons(self):
        for manifest in ({}, {"icon": "sun"}, {"icon": "plugin"}, {"icon": "glyph:03"},
                         {"icon": "glyph:fe"}, {"icon_bitmap": self.BITMAP},
                         {"icon": "", "icon_bitmap": self.BITMAP}):
            vm.check_icon(manifest)

    def test_invalid_icons(self):
        for manifest in ({"icon": "info2"}, {"icon": "Sun"}, {"icon": "GLYPH:03"},
                         {"icon": "glyph:3"}, {"icon": "glyph:003"}, {"icon": "glyph:00"},
                         {"icon": "glyph:20"}, {"icon": "glyph:FF"},
                         {"icon_bitmap": self.BITMAP[:-1]}, {"icon_bitmap": self.BITMAP + "0"},
                         {"icon_bitmap": "g" + self.BITMAP[1:]},
                         {"icon": "sun", "icon_bitmap": self.BITMAP}):
            with self.assertRaises(vm.ManifestError, msg=manifest):
                vm.check_icon(manifest)


class UartTriggerTest(unittest.TestCase):
    TRIGGER = {"rx": 3, "baud": 9600, "heads": [3, 4]}

    def test_valid(self):
        vm.check_capabilities("probe", {"uart": True, "grove": True, "uart_trigger": self.TRIGGER})
        vm.check_capabilities("probe", {"uart": True, "gpio_pins": [3], "uart_trigger": self.TRIGGER})

    def test_invalid(self):
        for caps in ({"grove": True}, {"uart": True, "gpio_pins": [4]}):
            with self.assertRaises(vm.ManifestError, msg=caps):
                vm.check_capabilities("probe", {**caps, "uart_trigger": self.TRIGGER})
        for change in ({"baud": 4800}, {"heads": []}, {"heads": [256]}, {"heads": [1, 2, 3, 4, 5]}, {"tx": 2}):
            with self.assertRaises(vm.ManifestError, msg=change):
                vm.check_capabilities("probe", {"uart": True, "grove": True,
                                                "uart_trigger": {**self.TRIGGER, **change}})


class GpioTriggerTest(unittest.TestCase):
    TRIGGER = {"pin": 3, "edge": "falling", "pull": "up"}

    def check(self, caps, **change):
        vm.check_capabilities("probe", {**caps, "gpio_trigger": {**self.TRIGGER, **change}})

    def test_valid(self):
        self.check({"grove": True})
        self.check({"gpio_pins": [7]}, pin=7, edge="rising", pull="none", debounce_ms=0)
        self.check({"grove": True, "uart": True, "uart_trigger": UartTriggerTest.TRIGGER}, pin=2)

    def test_invalid(self):
        for change in ({"pin": 0}, {"pin": 7}, {"edge": "any"}, {"pull": "strong"}, {"debounce_ms": 1001}, {"level": 1}):
            with self.assertRaises(vm.ManifestError, msg=change):
                self.check({"grove": True}, **change)
        for caps in ({}, {"grove": True, "uart": True, "uart_trigger": UartTriggerTest.TRIGGER}):
            with self.assertRaises(vm.ManifestError, msg=caps):
                self.check(caps)


class ApiLevelTest(unittest.TestCase):
    def test_levels_the_host_provides(self):
        for level in ("0.9", "0.9.0", "0.9.3", "0.9.5", "0.8.7"):
            vm.check_api_level(level)

    def test_newer_or_malformed_levels(self):
        for level in ("0.9.6", "0.10", "1.0", "0.9.", "0.9.3.1", ".9", "0", "0.9.x", "0.9.65536", ""):
            with self.assertRaises(vm.ManifestError, msg=level):
                vm.check_api_level(level)


def module(level, imports=(), nested_const=False) -> bytes:
    """A module that exports the API level and imports functions of "cdc"."""
    names = ("major", "minor", "patch")[:len(level)]
    imported = b"".join(b"\x03cdc" + bytes([len(name)]) + name.encode() + b"\x00\x00" for name in imports)
    exported = b"".join(
        bytes([len(name) + 20]) + b"plugin_required_api_" + name.encode() + bytes([0, len(imports) + i])
        for i, name in enumerate(names))
    ret = b"\x0f" if nested_const else b""
    bodies = [b"\x00\x41" + bytes([value]) + ret + b"\x0b" for value in level]
    code = b"".join(bytes([len(body)]) + body for body in bodies)
    return (HEADER + section(1, b"\x01\x60\x00\x01\x7f")
            + section(2, bytes([len(imports)]) + imported)
            + section(3, bytes([len(level)]) + bytes(len(level)))
            + section(7, bytes([len(level)]) + exported)
            + section(10, bytes([len(level)]) + code))


class WasmApiLevelTest(unittest.TestCase):
    def check(self, declared, *args, **kwargs):
        vm.check_wasm_api_level({"host_api_level_min": declared}, module(*args, **kwargs))

    def test_exported_level_equals_the_manifest(self):
        self.check("0.9.3", (0, 9, 3), ["host_log"])
        self.check("0.9", (0, 9, 0), nested_const=True)
        self.check("0.9", (0, 9))
        for declared, level in (("0.9.3", (0, 9, 4)), ("0.9.3", (0, 9)), ("0.9", (0, 8, 0)), ("0.9", (0,))):
            with self.assertRaises(vm.ManifestError):
                self.check(declared, level)

    def test_function_of_a_newer_level(self):
        self.check("0.9.3", (0, 9, 3), ["host_ui_announce"])
        with self.assertRaises(vm.ManifestError):
            self.check("0.9", (0, 9, 0), ["host_log", "host_ui_announce"])

    def test_capability_of_a_newer_level(self):
        needed = {"uart_trigger": vm.CAPABILITY_LEVELS["uart_trigger"]}
        vm.check_needed_levels({"host_api_level_min": "0.9.4"}, needed)
        with self.assertRaises(vm.ManifestError):
            vm.check_needed_levels({"host_api_level_min": "0.9.3"}, needed)

    def test_table_matches_the_header(self):
        """The functions host_api.h documents with "Host API level x.y.z"."""
        header = vm.HOST_API_HEADER.read_text()
        documented = {}
        for comment in re.finditer(r"/\*\*.*?\*/", header, re.S):
            level = re.search(r"Host API level (\d+\.\d+\.\d+)", comment.group())
            if not level:
                continue
            end = r"/\*\* \\} \*/" if "\\defgroup" in comment.group() else ";"
            block = header[comment.end():comment.end() + re.search(end, header[comment.end():]).start()]
            code = re.sub(r"/\*.*?\*/|//[^\n]*", "", block, flags=re.S)
            for name in re.findall(r"\b(host_\w+)\s*\(", code):
                documented[name] = vm.parse_api_level(level.group(1))
        self.assertEqual(documented, vm.FUNCTION_LEVELS)


if __name__ == "__main__":
    unittest.main()
