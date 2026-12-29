import copy
import json
import re
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools"))

import validate_conferences as vc  # noqa: E402

LIST = ROOT / "conferences.json"
CONSTS = ROOT / "plugins/congress/src/consts.rs"


@pytest.fixture
def data():
    return json.loads(LIST.read_text(encoding="utf-8"))


def check(data):
    return vc.check_list(json.dumps(data).encode())


def test_list_of_the_repository_is_valid():
    ids = [c["id"] for c in vc.check_list(LIST.read_bytes())]
    assert ids[:2] == ["40c3", "fosdem-2027"]


@pytest.mark.parametrize("field, value", [
    ("id", "40C3"), ("id", "own"), ("id", "x" * 33), ("name", ""), ("name", "x" * 25), ("name", "a\nb"),
    ("year", 2025), ("year", "2026"), ("start", "2026-12-31"), ("start", "27.12.2026"), ("end", "2027-02-30"),
    ("end", "2027-03-30"), ("timezone", "Europe/Nowhere"), ("utc_offset_min", 120), ("day_cut_hour", 13),
    ("format", "xcal"), ("url", "http://example.org/a"), ("url", "https://u@example.org/a"),
    ("url", "https://example.org/{year}"), ("url", "https://example.org/a b"), ("url", "https://example.org/" + "a" * 255),
    ("flags", ["unknown"]), ("credit", " "), ("checked", "today"), ("color", "red"),
    ("extra_feeds", [{"label": "a", "url": "https://example.org"}]),
    ("extra_feeds", [{"label": "a", "url": "ftp://example.org", "default": True}]),
])
def test_bad_field_is_rejected(data, field, value):
    data["conferences"][0][field] = value
    with pytest.raises(vc.ConferenceError):
        check(data)


@pytest.mark.parametrize("field", sorted(vc.REQUIRED))
def test_required_fields(data, field):
    del data["conferences"][0][field]
    with pytest.raises(vc.ConferenceError):
        check(data)


def test_file_rules(data):
    twice = copy.deepcopy(data)
    twice["conferences"].append(twice["conferences"][0])
    for bad in (twice, {**data, "schema": 2}, {**data, "conferences": []}, {"schema": 1}, []):
        with pytest.raises(vc.ConferenceError):
            check(bad)
    with pytest.raises(vc.ConferenceError):
        vc.check_list(b"{")
    with pytest.raises(vc.ConferenceError):
        vc.check_list(LIST.read_bytes() + b" " * vc.FILE_MAX)


def test_limits_are_those_of_the_plugin():
    text = CONSTS.read_text(encoding="utf-8")

    def const(name):
        factors = re.search(rf"pub const {name}: usize = ([0-9 *]+);", text).group(1).split("*")
        product = 1
        for factor in factors:
            product *= int(factor)
        return product

    assert const("CONFERENCES_FILE_MAX") == vc.FILE_MAX
    assert const("CONFERENCES_MAX") == vc.CONFERENCES_MAX
    assert const("CONF_ID_MAX") == vc.ID_MAX
    assert const("CONF_NAME_MAX") == vc.NAME_MAX
    assert const("CONF_CREDIT_MAX") == vc.CREDIT_MAX
    assert const("CONF_FEEDS_MAX") == vc.FEEDS_MAX
    assert const("URL_MAX") == vc.URL_MAX


def test_command_line(tmp_path, monkeypatch, capsys):
    monkeypatch.setattr(sys, "argv", ["validate_conferences.py", str(LIST)])
    assert vc.main() == 0
    bad = tmp_path / "bad.json"
    bad.write_text("{}")
    monkeypatch.setattr(sys, "argv", ["validate_conferences.py", str(bad)])
    assert vc.main() == 1
    assert "is missing" in capsys.readouterr().err
