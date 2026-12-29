# Contributing

## Add a conference to the schedule plugin

`conferences.json` lists the conferences the schedule plugin offers. Add an entry
and open a pull request; after the merge the list is served at
<https://krim404.github.io/cdc-badge-plugins/conferences.json>, and badges load it
within a day.

1. Find the iCal feed. pretalx serves `<server>/<event>/schedule/export/schedule.ics`.
   Load it once yourself and check that it has events with times.
2. If the feed is larger than 1 MiB, the server must answer range requests:
   `curl -sI -r 0-99 <url>` shows `206`. Set the flag `range` then.
3. Add the entry and run `python3 tools/validate_conferences.py conferences.json`.

| Field | Content |
|---|---|
| `id` | Lower case letters, digits and `-`. Favorites and alarms are bound to it: never change it |
| `name` | Name on the badge, at most 24 bytes |
| `year`, `start`, `end` | Year and first and last day, `YYYY-MM-DD` |
| `timezone`, `utc_offset_min` | IANA name and its UTC offset in minutes on these days |
| `day_cut_hour` | Optional, hour at which a day begins (6 without it): events before it belong to the evening before |
| `format` | `ical` |
| `url` | https address of the feed, of the main programme if there are several |
| `extra_feeds` | Optional, more feeds with `label`, `url` and `default` (loaded unless the user wants the main programme only) |
| `flags` | Optional: `range` (see above), `congress` (features of the Chaos Communication Congress) |
| `credit` | Optional, attribution or licence the source asks for, at most 80 bytes |
| `checked` | Day on which you loaded the feed |

The file holds at most 64 conferences in 16 KiB. The plugin skips entries with an
unknown `format` and ignores unknown fields, so new ones do not break installed
badges. `schema` changes only when older plugins could not read the file any more.
