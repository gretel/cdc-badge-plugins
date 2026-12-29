#!/usr/bin/env python3
"""Validate a plugin meta.json against the rules the firmware applies.

Run as: python tools/validate_manifest.py examples/hello_world/meta.json

The firmware reads a manifest with PluginManifest::parse and checks it with
CapabilityChecker::validate. This tool rejects every manifest the firmware
rejects. On top of that it requires a semver version and i18n.meta.name for
the catalog and rejects unknown capability names, which the firmware ignores.
Limits the firmware publishes in sdk/host_api.h are read from there.

With --wasm it also checks the built module: its initial linear memory fits
linear_memory_kb, as the firmware requires at load, the API level it exports is
host_api_level_min, and it imports no function of a newer level:
  python tools/validate_manifest.py --wasm dist/hello_world.wasm dist/hello_world.meta.json
"""

import argparse
import json
import re
import sys
from pathlib import Path
from typing import Optional

HOST_API_HEADER = Path(__file__).resolve().parent.parent / "sdk" / "host_api.h"


def header_define(name: str) -> int:
    match = re.search(rf"^#define\s+{name}\s+(\d+)\b", HOST_API_HEADER.read_text(), re.M)
    if not match:
        raise SystemExit(f"{HOST_API_HEADER}: no #define {name}")
    return int(match.group(1))


HOST_API_LEVEL_MAJOR = header_define("HOST_API_LEVEL_MAJOR")
HOST_API_LEVEL_MINOR = header_define("HOST_API_LEVEL_MINOR")
HOST_API_LEVEL_PATCH = header_define("HOST_API_LEVEL_PATCH")
# What came with a patch level of the host API, as host_api.h documents it
# ("Host API level 0.9.3"). Patch levels start with 0.9.3; functions of the
# firmware versions before it belong to level 0.9.
FUNCTION_LEVELS = dict.fromkeys((
    "host_ui_announce", "host_ui_desc_amend", "host_ui_desc_begin", "host_ui_desc_commit",
    "host_ui_desc_get", "host_ui_set_list_item_alt",
), (0, 9, 3))
CAPABILITY_LEVELS = {"uart_trigger": (0, 9, 4), "gpio_trigger": (0, 9, 4)}
RMEM_NAME_MAX = header_define("HOST_RMEM_NAME_MAX")
ECC_NAME_MAX = header_define("HOST_ECC_NAME_MAX")

REQUIRED_STRINGS = ("id", "version", "host_api_level_min")
OPTIONAL_STRINGS = ("author", "icon", "icon_bitmap")
ID_PATTERN = re.compile(r"[a-z][a-z0-9_]{1,31}")
VERSION_PATTERN = re.compile(r"\d+\.\d+\.\d+")
API_LEVEL_PATTERN = re.compile(r"(\d{1,5})\.(\d{1,5})(?:\.(\d{1,5}))?")
UINT8_MAX = 0xFF
UINT16_MAX = 0xFFFF
INT32_MIN, INT32_MAX = -(2**31), 2**31 - 1

# CapabilityChecker.cpp LINEAR_MEMORY_MIN_KB / LINEAR_MEMORY_MAX_KB and the
# PluginManifest.h default. The firmware rounds the value up to whole 64 KB
# pages and caps the plugin's linear memory with it.
LINEAR_MEMORY_MIN_KB = 16
LINEAR_MEMORY_MAX_KB = 4096
LINEAR_MEMORY_DEFAULT_KB = 64
WASM_PAGE_KB = 64
WASM_SECTION_IMPORT = 2
WASM_SECTION_MEMORY = 5
WASM_SECTION_EXPORT = 7
WASM_SECTION_CODE = 10
WASM_OP_I32_CONST = 0x41
WASM_OP_RETURN = 0x0F
WASM_OP_END = 0x0B
WASM_IMPORT_FUNC = 0
WASM_IMPORT_TABLE = 1
WASM_IMPORT_MEMORY = 2
WASM_LIMITS_HAS_MAX = 0x01

# Built-in icons of the firmware (cdc_views Icons.h, IconArt.inc): the bitmap icons
# in id order from 0x100, and the CP437 glyphs "glyph:XX" except the empty ones.
BITMAP_ICON_NAMES = (
    "sun", "alarm", "calendar", "key", "mail", "wifi", "bluetooth", "beacon", "usb",
    "lock", "gear", "star", "heart", "info", "sensor", "camera", "music", "game",
    "chat", "user", "card", "printer", "home", "globe", "plugin",
)
GLYPH_ICON_PATTERN = re.compile(r"glyph:([0-9A-Fa-f]{2})")
EMPTY_GLYPHS = {0x00, 0x20, 0xFF}
# 16 rows of 2 bytes, most significant bit = leftmost pixel, set bit = black.
ICON_BITMAP_PATTERN = re.compile(r"[0-9A-Fa-f]{64}")

# Prerequisites the firmware checks (Prerequisites.cpp); any other name stops the start.
KNOWN_PREREQUISITES = {
    "wifi_connected", "time_synced", "battery_min", "usb_connected",
    "not_charging", "min_free_psram", "min_free_dram", "unlocked",
}
ON_FAIL_VALUES = {"abort", "warn", "callback"}

# Plugin pin whitelist of the firmware (PluginGpioPolicy.h). 43/44 are UART0,
# usable while the firmware runs without a UART console.
ALLOWED_PINS = {2, 3, 4, 5, 6, 7, 9, 14, 15, 16, 40, 43, 44}
PIN_FIELDS = ("gpio_pins", "pwm_pins", "adc_pins")
# Capabilities whose host API takes its pins through the GPIO pin lock.
PIN_USER_CAPABILITIES = ("pixel_strip", "uart", "spi")
# I2C bus 0 is the internal charger and IO expander bus (CapabilityChecker.cpp).
RESERVED_I2C_BUS = 0

NVS_PREFIX = "plg_"
NVS_NAMESPACE_MAX_LEN = 15
NVS_NAMESPACE_PATTERN = re.compile(r"[a-z0-9_]+")

UUID128_PATTERN = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")

# ExtFeatureName.h: names of 1-32 chars, at most EXT_FEATURE_MAX_PER_PLUGIN entries.
FEATURE_NAME_PATTERN = re.compile(r"[a-z][a-z0-9_]{0,31}")
FEATURE_MAX_PER_PLUGIN = 4

# UartTriggerSpec and GpioTriggerSpec of TriggerCore.h.
UART_TRIGGER_BAUD_MIN = 9600
UART_TRIGGER_BAUD_MAX = 115200
UART_TRIGGER_HEADS_MAX = 4
GPIO_TRIGGER_EDGES = {"rising", "falling"}
GPIO_TRIGGER_PULLS = {"up", "down", "none"}
GPIO_TRIGGER_DEBOUNCE_MAX_MS = 1000
GROVE_PINS = {2, 3}
SAO_PINS = {15, 16}

BOOL_CAPABILITIES = {
    "wifi", "ble", "http", "socket", "ui_exclusive", "display_lowlevel", "sao",
    "grove", "pixel_strip", "uart", "spi", "background", "usb_cdc", "prevent_sleep", "autoload",
    "vfat", "vcard", "net_listen", "alarm", "key_access",
}
STRING_LIST_CAPABILITIES = {"rmem", "ecc", "ble_service_uuids", "message_types", "provides"}
INT_LIST_CAPABILITIES = {"gpio_pins", "pwm_pins", "adc_pins", "i2c_bus"}
KNOWN_CAPABILITIES = (
    BOOL_CAPABILITIES | STRING_LIST_CAPABILITIES | INT_LIST_CAPABILITIES
    | {"nvs_namespace", "uart_trigger", "gpio_trigger"}
)


class ManifestError(Exception):
    pass


def fail(path: Path, msg: str) -> None:
    print(f"{path}: ERROR: {msg}", file=sys.stderr)
    raise SystemExit(1)


def reject_duplicates(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ManifestError(f"key '{key}' appears twice in one object")
        obj[key] = value
    return obj


def reject_constant(name: str):
    raise ManifestError(f"'{name}' is not valid JSON")


def is_int(value) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def is_object(value) -> bool:
    return isinstance(value, dict)


def check_string_list(field: str, values, pattern=None, max_len=None) -> None:
    if not isinstance(values, list) or not all(isinstance(v, str) for v in values):
        raise ManifestError(f"{field} must be a list of strings")
    for v in values:
        if max_len is not None and not 1 <= len(v) <= max_len:
            raise ManifestError(f"{field} name '{v}' must be 1-{max_len} chars")
        if pattern is not None and not pattern.fullmatch(v):
            raise ManifestError(f"{field} entry '{v}' must match {pattern.pattern}")


def level_str(level: tuple) -> str:
    return ".".join(map(str, level))


def parse_api_level(level: str) -> tuple:
    """MAJOR.MINOR[.PATCH], a missing PATCH is 0."""
    match = API_LEVEL_PATTERN.fullmatch(level)
    parts = [int(part or 0) for part in match.groups()] if match else []
    if not parts or any(part > UINT16_MAX for part in parts):
        raise ManifestError("host_api_level_min must be MAJOR.MINOR or MAJOR.MINOR.PATCH")
    return tuple(parts)


def check_api_level(level: str) -> None:
    """The same major and a (minor, patch) up to the host's."""
    major, minor, patch = parse_api_level(level)
    if major != HOST_API_LEVEL_MAJOR or (minor, patch) > (HOST_API_LEVEL_MINOR, HOST_API_LEVEL_PATCH):
        raise ManifestError(f"host_api_level_min {level} is not provided by host API "
                            f"{HOST_API_LEVEL_MAJOR}.{HOST_API_LEVEL_MINOR}.{HOST_API_LEVEL_PATCH}")


def check_needed_levels(manifest, needed) -> None:
    """Older firmware must refuse a plugin that needs more than it provides."""
    declared = parse_api_level(manifest["host_api_level_min"])
    for name, level in sorted(needed.items()):
        if level > declared:
            raise ManifestError(f"{name} needs host_api_level_min {level_str(level)}, "
                                f"the manifest says {manifest['host_api_level_min']}")


def check_i18n(i18n) -> None:
    if not is_object(i18n):
        raise ManifestError("i18n must be an object")
    if not isinstance(i18n.get("default_language", ""), str):
        raise ManifestError("i18n.default_language must be a string")
    for section in ("meta", "strings"):
        entries = i18n.get(section, {})
        if not is_object(entries):
            raise ManifestError(f"i18n.{section} must be an object")
        for key, by_lang in entries.items():
            if not is_object(by_lang) or not all(isinstance(t, str) for t in by_lang.values()):
                raise ManifestError(f"i18n.{section}.{key} must map languages to strings")
    if "name" not in i18n.get("meta", {}):
        raise ManifestError("i18n.meta.name is required")


def check_icon(manifest) -> None:
    """An empty string counts as absent, as in the firmware."""
    name = manifest.get("icon", "")
    bitmap = manifest.get("icon_bitmap", "")
    if name and bitmap:
        raise ManifestError("'icon' and 'icon_bitmap' are mutually exclusive")
    if name and name not in BITMAP_ICON_NAMES:
        glyph = GLYPH_ICON_PATTERN.fullmatch(name)
        if not glyph or int(glyph.group(1), 16) in EMPTY_GLYPHS:
            raise ManifestError(f"icon '{name}' is neither a built-in icon name nor a "
                                "non-empty 'glyph:XX'")
    if bitmap and not ICON_BITMAP_PATTERN.fullmatch(bitmap):
        raise ManifestError("icon_bitmap must be exactly 64 hex digits")


def granted_pins(caps) -> set:
    granted = {pin for field in PIN_FIELDS for pin in caps.get(field, [])}
    granted |= GROVE_PINS if caps.get("grove") else set()
    granted |= SAO_PINS if caps.get("sao") else set()
    return granted


def check_gpio_trigger(caps) -> None:
    trigger = caps["gpio_trigger"]
    required = {"pin", "edge", "pull"}
    if not is_object(trigger) or not required <= set(trigger) <= required | {"debounce_ms"}:
        raise ManifestError("gpio_trigger must be an object with 'pin', 'edge', 'pull' and optionally 'debounce_ms'")
    pin = trigger["pin"]
    if not is_int(pin) or pin not in ALLOWED_PINS:
        raise ManifestError(f"gpio_trigger: GPIO {pin} is not on the plugin pin whitelist {sorted(ALLOWED_PINS)}")
    if pin not in granted_pins(caps):
        raise ManifestError(f"gpio_trigger: GPIO {pin} is not granted: needs 'grove', 'sao' or an entry in gpio_pins")
    if "uart_trigger" in caps and caps["uart_trigger"]["rx"] == pin:
        raise ManifestError(f"gpio_trigger: GPIO {pin} is the rx pin of uart_trigger")
    if trigger["edge"] not in GPIO_TRIGGER_EDGES or trigger["pull"] not in GPIO_TRIGGER_PULLS:
        raise ManifestError(f"gpio_trigger edge must be one of {sorted(GPIO_TRIGGER_EDGES)}, "
                            f"pull one of {sorted(GPIO_TRIGGER_PULLS)}")
    debounce = trigger.get("debounce_ms", 0)
    if not is_int(debounce) or not 0 <= debounce <= GPIO_TRIGGER_DEBOUNCE_MAX_MS:
        raise ManifestError(f"gpio_trigger debounce_ms must be 0-{GPIO_TRIGGER_DEBOUNCE_MAX_MS}")


def check_uart_trigger(caps) -> None:
    trigger = caps["uart_trigger"]
    if not is_object(trigger) or set(trigger) != {"rx", "baud", "heads"}:
        raise ManifestError("uart_trigger must be an object with 'rx', 'baud' and 'heads'")
    if not caps.get("uart") or not is_int(trigger["rx"]) or trigger["rx"] not in granted_pins(caps):
        raise ManifestError("uart_trigger needs 'uart' and its rx pin granted")
    if not is_int(trigger["baud"]) or not UART_TRIGGER_BAUD_MIN <= trigger["baud"] <= UART_TRIGGER_BAUD_MAX:
        raise ManifestError(f"uart_trigger baud must be {UART_TRIGGER_BAUD_MIN}-{UART_TRIGGER_BAUD_MAX}")
    heads = trigger["heads"]
    if not isinstance(heads, list) or not 1 <= len(heads) <= UART_TRIGGER_HEADS_MAX or not all(
        is_int(head) and 0 <= head <= UINT8_MAX for head in heads
    ):
        raise ManifestError(f"uart_trigger heads must be 1-{UART_TRIGGER_HEADS_MAX} integers 0-{UINT8_MAX}")


def check_capabilities(manifest_id: str, caps) -> None:
    if not is_object(caps):
        raise ManifestError("capabilities must be an object")

    for name, value in caps.items():
        if name not in KNOWN_CAPABILITIES:
            raise ManifestError(f"unknown capability '{name}'")
        if name in BOOL_CAPABILITIES and not isinstance(value, bool):
            raise ManifestError(f"capability '{name}' must be true or false")
        if name in INT_LIST_CAPABILITIES and not (
            isinstance(value, list) and all(is_int(v) and 0 <= v <= UINT8_MAX for v in value)
        ):
            raise ManifestError(f"{name} must be a list of integers 0-{UINT8_MAX}")

    check_string_list("rmem", caps.get("rmem", []), max_len=RMEM_NAME_MAX)
    check_string_list("ecc", caps.get("ecc", []), max_len=ECC_NAME_MAX)
    check_string_list("ble_service_uuids", caps.get("ble_service_uuids", []), UUID128_PATTERN)
    check_string_list("message_types", caps.get("message_types", []))
    provides = caps.get("provides", [])
    check_string_list("provides", provides, FEATURE_NAME_PATTERN)
    if len(provides) > FEATURE_MAX_PER_PLUGIN:
        raise ManifestError(f"provides exceeds {FEATURE_MAX_PER_PLUGIN} entries")

    for field in PIN_FIELDS:
        for pin in caps.get(field, []):
            if pin not in ALLOWED_PINS:
                raise ManifestError(f"{field}: GPIO {pin} is not on the plugin pin whitelist "
                                    f"{sorted(ALLOWED_PINS)}")
    if RESERVED_I2C_BUS in caps.get("i2c_bus", []):
        raise ManifestError(f"I2C bus {RESERVED_I2C_BUS} is reserved for internal hardware")

    for name in PIN_USER_CAPABILITIES:
        if caps.get(name) and not (
            caps.get("grove") or caps.get("sao") or any(caps.get(f) for f in PIN_FIELDS)
        ):
            raise ManifestError(f"{name} needs a granted pin: 'grove', 'sao' or a pin list")

    if "uart_trigger" in caps:
        check_uart_trigger(caps)
    if "gpio_trigger" in caps:
        check_gpio_trigger(caps)

    ns = caps.get("nvs_namespace", "")
    if not isinstance(ns, str):
        raise ManifestError("nvs_namespace must be a string")
    if ns:
        prefix = (NVS_PREFIX + manifest_id)[:NVS_NAMESPACE_MAX_LEN]
        if len(ns) > NVS_NAMESPACE_MAX_LEN:
            raise ManifestError(f"nvs_namespace '{ns}' exceeds {NVS_NAMESPACE_MAX_LEN} chars "
                                "(NVS hard limit)")
        if not ns.startswith(prefix):
            raise ManifestError(f"nvs_namespace '{ns}' must start with '{prefix}' "
                                f"('{NVS_PREFIX}<id>' cut to {NVS_NAMESPACE_MAX_LEN} chars)")
        if not NVS_NAMESPACE_PATTERN.fullmatch(ns):
            raise ManifestError(f"nvs_namespace '{ns}' must be [a-z0-9_] only")
    elif caps.get("rmem"):
        raise ManifestError("rmem needs nvs_namespace")


def check_prerequisites(prereqs, caps) -> None:
    if not is_object(prereqs):
        raise ManifestError("prerequisites must be an object")
    for name, spec in prereqs.items():
        if name not in KNOWN_PREREQUISITES:
            raise ManifestError(f"unknown prerequisite '{name}'")
        if not is_object(spec):
            raise ManifestError(f"prerequisite '{name}' must be an object")
        for key, value in spec.items():
            if not (isinstance(value, (str, bool))
                    or (is_int(value) and INT32_MIN <= value <= INT32_MAX)):
                raise ManifestError(f"prerequisite '{name}': '{key}' must be a string, "
                                    "a boolean or a 32-bit integer")
        on_fail = spec.get("on_fail", "abort")
        if on_fail not in ON_FAIL_VALUES:
            raise ManifestError(f"prerequisite '{name}': on_fail must be one of "
                                f"{sorted(ON_FAIL_VALUES)}, got '{on_fail}'")
        if name == "wifi_connected" and not caps.get("wifi"):
            raise ManifestError("prerequisite 'wifi_connected' needs capability 'wifi'")


def check_manifest(manifest) -> None:
    if not is_object(manifest):
        raise ManifestError("manifest must be a JSON object")

    for field in REQUIRED_STRINGS:
        if not isinstance(manifest.get(field), str) or not manifest[field]:
            raise ManifestError(f"'{field}' must be a non-empty string")
    for field in OPTIONAL_STRINGS:
        if not isinstance(manifest.get(field, ""), str):
            raise ManifestError(f"'{field}' must be a string")

    if not ID_PATTERN.fullmatch(manifest["id"]):
        raise ManifestError(f"id '{manifest['id']}' must match {ID_PATTERN.pattern}")
    if not VERSION_PATTERN.fullmatch(manifest["version"]):
        raise ManifestError(f"version must be semver MAJOR.MINOR.PATCH, got '{manifest['version']}'")
    check_api_level(manifest["host_api_level_min"])
    check_icon(manifest)

    lm = manifest.get("linear_memory_kb", LINEAR_MEMORY_DEFAULT_KB)
    if not is_int(lm) or not LINEAR_MEMORY_MIN_KB <= lm <= LINEAR_MEMORY_MAX_KB:
        raise ManifestError(f"linear_memory_kb must be an integer in "
                            f"[{LINEAR_MEMORY_MIN_KB}, {LINEAR_MEMORY_MAX_KB}], got {lm!r}")

    check_i18n(manifest.get("i18n", {}))
    caps = manifest.get("capabilities", {})
    check_capabilities(manifest["id"], caps)
    check_needed_levels(manifest, {name: CAPABILITY_LEVELS[name] for name in caps if name in CAPABILITY_LEVELS})
    check_prerequisites(manifest.get("prerequisites", {}), caps)


def read_leb_u32(data: bytes, pos: int) -> tuple[int, int]:
    value = shift = 0
    while True:
        if pos >= len(data) or shift > 28:
            raise ManifestError("wasm: truncated or overlong LEB128")
        byte = data[pos]
        pos += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if not byte & 0x80:
            return value, pos


def read_name(data: bytes, pos: int) -> tuple[str, int]:
    length, pos = read_leb_u32(data, pos)
    return data[pos:pos + length].decode(), pos + length


def skip_limits(data: bytes, pos: int) -> int:
    flags = data[pos]
    pos = read_leb_u32(data, pos + 1)[1]
    return read_leb_u32(data, pos)[1] if flags & WASM_LIMITS_HAS_MAX else pos


def wasm_section(data: bytes, wanted: int) -> tuple[int, int]:
    """(entry count, position of the first entry) of a section; (0, 0) without it."""
    if data[:4] != b"\0asm":
        raise ManifestError("wasm: bad magic")
    pos = 8
    while pos < len(data):
        section = data[pos]
        size, pos = read_leb_u32(data, pos + 1)
        if section == wanted:
            return read_leb_u32(data, pos)
        pos += size
    return 0, 0


def wasm_imports(data: bytes) -> list[tuple[int, str, int]]:
    """(kind, name, position of the type) of every import."""
    imports = []
    count, pos = wasm_section(data, WASM_SECTION_IMPORT)
    for _ in range(count):
        _module, pos = read_name(data, pos)
        name, pos = read_name(data, pos)
        kind = data[pos]
        pos += 1
        imports.append((kind, name, pos))
        if kind == WASM_IMPORT_FUNC:
            pos = read_leb_u32(data, pos)[1]
        elif kind == WASM_IMPORT_TABLE:
            pos = skip_limits(data, pos + 1)
        elif kind == WASM_IMPORT_MEMORY:
            pos = skip_limits(data, pos)
        else:
            pos += 2  # global: value type and mutability
    return imports


def wasm_initial_memory_pages(data: bytes) -> int:
    """Initial pages of memory 0, defined or imported; 0 without a memory."""
    for kind, _name, pos in wasm_imports(data):
        if kind == WASM_IMPORT_MEMORY:
            return read_leb_u32(data, pos + 1)[0]
    count, pos = wasm_section(data, WASM_SECTION_MEMORY)
    return read_leb_u32(data, pos + 1)[0] if count else 0


def wasm_constant_export(data: bytes, wanted: str) -> Optional[int]:
    """Value of an exported function that only returns a constant from 0 to
    2^28 - 1; None without that export."""
    index = None
    count, pos = wasm_section(data, WASM_SECTION_EXPORT)
    for _ in range(count):
        name, pos = read_name(data, pos)
        kind = data[pos]
        value, pos = read_leb_u32(data, pos + 1)
        if kind == WASM_IMPORT_FUNC and name == wanted:
            index = value
    if index is None:
        return None
    imported = sum(kind == WASM_IMPORT_FUNC for kind, _name, _pos in wasm_imports(data))
    pos = wasm_section(data, WASM_SECTION_CODE)[1]
    for _ in range(index - imported):
        size, pos = read_leb_u32(data, pos)
        pos += size
    pos = read_leb_u32(data, pos)[1]
    # No locals, i32.const, optional return, end. The constant is a signed
    # LEB128, which reads as unsigned while it is not negative.
    if data[pos:pos + 2] == bytes([0, WASM_OP_I32_CONST]):
        value, pos = read_leb_u32(data, pos + 2)
        pos += data[pos] == WASM_OP_RETURN
        if data[pos] == WASM_OP_END:
            return value
    raise ManifestError(f"wasm: {wanted} does not return a constant")


def check_wasm_api_level(manifest, wasm: bytes) -> None:
    """The firmware reads the exports; without the patch export it takes 0."""
    declared = parse_api_level(manifest["host_api_level_min"])
    exported = tuple(wasm_constant_export(wasm, f"plugin_required_api_{part}")
                     for part in ("major", "minor", "patch"))
    if None in exported[:2]:
        raise ManifestError("wasm: plugin_required_api_major or _minor is missing")
    exported = (*exported[:2], exported[2] or 0)
    if exported != declared:
        raise ManifestError(f"wasm exports API level {level_str(exported)}, "
                            f"host_api_level_min is {level_str(declared)}")
    imported = {name for kind, name, _pos in wasm_imports(wasm) if kind == WASM_IMPORT_FUNC}
    check_needed_levels(manifest, {name: level for name, level in FUNCTION_LEVELS.items() if name in imported})


def check_wasm_memory(manifest, wasm: bytes) -> None:
    """The firmware refuses a module whose initial memory exceeds the cap."""
    lm = manifest.get("linear_memory_kb", LINEAR_MEMORY_DEFAULT_KB)
    cap_pages = -(-lm // WASM_PAGE_KB)
    initial_pages = wasm_initial_memory_pages(wasm)
    if initial_pages > cap_pages:
        raise ManifestError(f"wasm starts with {initial_pages * WASM_PAGE_KB} KB linear memory, "
                            f"linear_memory_kb {lm} allows {cap_pages * WASM_PAGE_KB} KB")


def validate(path: Path, wasm_path: Optional[Path] = None) -> None:
    try:
        with path.open("r", encoding="utf-8") as f:
            manifest = json.load(f, object_pairs_hook=reject_duplicates,
                                 parse_constant=reject_constant)
        check_manifest(manifest)
        if wasm_path is not None:
            wasm = wasm_path.read_bytes()
            check_wasm_memory(manifest, wasm)
            check_wasm_api_level(manifest, wasm)
    except (ManifestError, ValueError, OSError, IndexError) as e:
        fail(path, str(e))
    print(f"{path}: OK")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifests", nargs="+", help="Paths to meta.json files")
    parser.add_argument("--wasm", type=Path,
                        help="built module of the one manifest given; checks its memory and its API level")
    args = parser.parse_args()
    if args.wasm is not None and len(args.manifests) != 1:
        parser.error("--wasm takes exactly one manifest")
    for m in args.manifests:
        validate(Path(m), args.wasm)
    return 0


if __name__ == "__main__":
    sys.exit(main())
