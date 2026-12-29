#!/usr/bin/env python3
"""Check conferences.json, the list of conferences the schedule plugin offers.

The plugin (`plugins/congress`) loads the file from the GitHub Pages site and
skips entries it cannot use, so a mistake would make a conference disappear
without a message. The limits below are those of `src/consts.rs` and
`src/conference.rs` of the plugin; a test compares them.
"""

import argparse
import json
import re
import sys
from datetime import date, datetime, timedelta
from pathlib import Path
from urllib.parse import urlsplit
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

SCHEMA = 1
FILE_MAX = 16 * 1024
CONFERENCES_MAX = 64
ID_MAX = 32
NAME_MAX = 24
CREDIT_MAX = 80
FEEDS_MAX = 8
URL_MAX = 255
DAY_CUT_MAX = 12
DAYS_MAX = 31
FORMATS = {"ical"}
FLAGS = {"congress", "range"}

REQUIRED = {
    "id": str, "name": str, "year": int, "start": str, "end": str, "timezone": str,
    "utc_offset_min": int, "format": str, "url": str, "checked": str,
}
OPTIONAL = {"day_cut_hour": int, "extra_feeds": list, "flags": list, "credit": str}
FEED = {"label": str, "url": str, "default": bool}


class ConferenceError(ValueError):
    pass


def check_fields(where: str, entry: object, required: dict, optional: dict) -> None:
    if not isinstance(entry, dict):
        raise ConferenceError(f"{where}: must be an object")
    for name in required.keys() - entry.keys():
        raise ConferenceError(f"{where}: {name} is missing")
    for name, value in entry.items():
        kind = {**required, **optional}.get(name)
        if kind is None:
            raise ConferenceError(f"{where}: unknown field {name}")
        if type(value) is not kind:
            raise ConferenceError(f"{where}: {name} must be of type {kind.__name__}")


def check_text(where: str, text: str, limit: int) -> None:
    if not text or text != text.strip() or not text.isprintable():
        raise ConferenceError(f"{where}: must be printable text without spaces around it")
    if len(text.encode()) > limit:
        raise ConferenceError(f"{where}: is longer than {limit} bytes")


def check_url(where: str, url: str) -> None:
    host = r"[A-Za-z0-9][A-Za-z0-9.-]*(:[0-9]+)?"
    if not re.fullmatch(rf"https://{host}([/?#][!-~]*)?", url) or re.search(r'[{}\\"]', url):
        raise ConferenceError(f"{where}: must be an https address without spaces, user name or placeholders")
    if len(url) > URL_MAX:
        raise ConferenceError(f"{where}: is longer than {URL_MAX} bytes")


def parse_date(where: str, text: str) -> date:
    if not re.fullmatch(r"\d{4}-\d\d-\d\d", text):
        raise ConferenceError(f"{where}: must be a date like 2027-01-30")
    try:
        return date.fromisoformat(text)
    except ValueError as e:
        raise ConferenceError(f"{where}: {e}") from e


def check_days(where: str, entry: dict) -> None:
    start = parse_date(f"{where}.start", entry["start"])
    end = parse_date(f"{where}.end", entry["end"])
    parse_date(f"{where}.checked", entry["checked"])
    if not start <= end <= start + timedelta(days=DAYS_MAX):
        raise ConferenceError(f"{where}: end must follow start within {DAYS_MAX} days")
    if entry["year"] != start.year:
        raise ConferenceError(f"{where}: year must be the year of start")
    try:
        zone = ZoneInfo(entry["timezone"])
    except (ZoneInfoNotFoundError, ValueError) as e:
        raise ConferenceError(f"{where}: unknown timezone {entry['timezone']}") from e
    for day in (start, end):
        noon = datetime(day.year, day.month, day.day, 12, tzinfo=zone)
        if noon.utcoffset() != timedelta(minutes=entry["utc_offset_min"]):
            raise ConferenceError(f"{where}: utc_offset_min does not match {entry['timezone']} on {day}")


def check_conference(where: str, entry: object) -> None:
    check_fields(where, entry, REQUIRED, OPTIONAL)
    if not re.fullmatch(rf"[a-z0-9-]{{1,{ID_MAX}}}", entry["id"]) or entry["id"] == "own":
        raise ConferenceError(f"{where}: id must be up to {ID_MAX} of a-z, 0-9 and -, and not own")
    check_text(f"{where}.name", entry["name"], NAME_MAX)
    if "credit" in entry:
        check_text(f"{where}.credit", entry["credit"], CREDIT_MAX)
    if entry["format"] not in FORMATS:
        raise ConferenceError(f"{where}: format must be one of {sorted(FORMATS)}")
    if not 0 <= entry.get("day_cut_hour", 0) <= DAY_CUT_MAX:
        raise ConferenceError(f"{where}: day_cut_hour must be 0 to {DAY_CUT_MAX}")
    flags = entry.get("flags", [])
    if any(flag not in FLAGS for flag in flags):
        raise ConferenceError(f"{where}: flags must be of {sorted(FLAGS)}")
    check_url(f"{where}.url", entry["url"])
    feeds = entry.get("extra_feeds", [])
    if len(feeds) > FEEDS_MAX:
        raise ConferenceError(f"{where}: more than {FEEDS_MAX} extra_feeds")
    for n, feed in enumerate(feeds):
        check_fields(f"{where}.extra_feeds[{n}]", feed, FEED, {})
        check_text(f"{where}.extra_feeds[{n}].label", feed["label"], NAME_MAX)
        check_url(f"{where}.extra_feeds[{n}].url", feed["url"])
    check_days(where, entry)


def check_list(raw: bytes) -> list:
    """Check the file content; returns the conferences."""
    if len(raw) > FILE_MAX:
        raise ConferenceError(f"the file is larger than {FILE_MAX} bytes")
    try:
        data = json.loads(raw)
    except ValueError as e:
        raise ConferenceError(f"no valid JSON: {e}") from e
    check_fields("file", data, {"schema": int, "conferences": list}, {})
    if data["schema"] != SCHEMA:
        raise ConferenceError(f"schema must be {SCHEMA}")
    conferences = data["conferences"]
    if not 1 <= len(conferences) <= CONFERENCES_MAX:
        raise ConferenceError(f"there must be 1 to {CONFERENCES_MAX} conferences")
    for n, entry in enumerate(conferences):
        check_conference(f"conferences[{n}]", entry)
    ids = [entry["id"] for entry in conferences]
    for name in {i for i in ids if ids.count(i) > 1}:
        raise ConferenceError(f"id {name} is used twice")
    return conferences


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("file", type=Path)
    args = parser.parse_args()
    try:
        conferences = check_list(args.file.read_bytes())
    except (OSError, ConferenceError) as e:
        print(f"{args.file}: {e}", file=sys.stderr)
        return 1
    print(f"{args.file}: OK, {len(conferences)} conferences")
    return 0


if __name__ == "__main__":
    sys.exit(main())
