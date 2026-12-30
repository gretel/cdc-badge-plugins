# Creatures export

Turns the journal of the plugin [Creatures](../README.md) into one HTML page with all
cards in colour, with search, filters and sorting. The page is a single file and works
offline.

## Use

Needs Python 3.9 or newer. Connect the badge by USB and run in this folder:

```sh
pip install pyserial
python creatures_export.py
```

The script finds the badge, asks for its PIN and writes `creatures.html`. It changes
nothing on the badge. Close other programs that use the serial port first, for example
the web flasher.

| Option | What it does |
|--------|--------------|
| `--out FILE` | name of the page, `creatures.html` without it |
| `--csv FILE` | also writes a table |
| `--save FOLDER` | also keeps a copy of the journal files, a backup |
| `--title TEXT` | heading of the page |
| `--port PORT` | serial port, needed with more than one badge, for example `COM5` or `/dev/ttyACM0` |

`BADGE_PIN` in the environment answers the question for the PIN. A wrong PIN is sent
once and counts as a failed try on the badge.

## From a copy

With a folder the script needs neither a badge nor pyserial:

```sh
python creatures_export.py backup/ --out creatures.html
```

The folder is one written by `--save`, or `data/creatures` from the USB drive of the
badge.

## Good to know

- The page contains the secret texts of the cards, behind a click on each card.
- A traded copy shows the badge it came from in place of the seal; the table has a
  column for it.
- Journals of the versions 0.1.0 and 0.2.0 can be read.
- Damaged entries are left out, and the script says how many.
- Cards and pictures belong to MysteryHack and the inventors of the creatures,
  <https://creaturecards.de>.
- Tested on macOS with a badge that holds 105 creatures.
