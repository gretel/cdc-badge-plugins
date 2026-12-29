# RFID reader

Reads and writes RFID and NFC tags of ISO 14443 A (13.56 MHz) with an MFRC522 or
a compatible reader chip on I2C, for example the M5Stack units RFID (RC522) and
RFID2 (WS1850S).

## Wiring

The reader answers at I2C address 0x28. The plugin looks for it on the Grove
port first, then on the expansion bus.

| Reader | Grove port | SAO port or pin header |
|--------|------------|------------------------|
| SDA | GPIO 3 (GV1) | GPIO 47 |
| SCL | GPIO 2 (GV0) | GPIO 48 |
| VCC | VCC | 3V3 |
| GND | GND | GND |

An M5Stack unit plugs into the Grove port with its own cable. I2C on the Grove
port needs a firmware with `HOST_I2C_BUS_GROVE`; older firmware finds the
reader on the expansion bus only.

## Reading

Hold a tag to the reader while the plugin is open. The list shows the last 30
tags, newest first, and the stored dumps below them. Both stay after a restart.
`Y` opens the menu of a row:

| Entry | What it does |
|-------|--------------|
| Show content | kind, UID, manufacturer and the NDEF records: links, texts, contacts |
| Technical details | ATQA, SAK, chip version, ATS, originality signature, counters, lock bits, NDEF container, password protection, access rights of every MIFARE Classic sector; a stored dump has only what its pages say |
| Raw data | every page or block in hex |
| Save contact | adds the contact on the tag to the received contacts |
| Write to a tag | clones the memory to another tag of the same family; offered for every tag that could be read |
| Save, Delete | stores the dump as a file or removes it |

| Tag | Kind and UID | Memory | Write |
|-----|--------------|--------|-------|
| NTAG210 to NTAG216, MIFARE Ultralight, C and EV1 | yes | yes | yes |
| Other Type 2 tags | yes | yes | no |
| MIFARE Classic, Mini | yes | sectors with a documented default key | those sectors |
| MIFARE Plus, DESFire, other ISO 14443-4 cards | yes | no | no |

FeliCa, ISO 15693 and 125 kHz tags do not answer this reader. The reader cannot
act as a tag itself, so a phone reads a written tag, not the badge.

Dumps are the files `<name>.rfid` in the plugin's folder.

## Writing

`3` opens the menu to write the own contact, a link or a text, or to empty a
tag. The plugin then waits for a tag, shows its kind and UID and asks before it
overwrites it. Every page is read back.

The plugin writes user pages only: never the UID, lock bits, capability
container, configuration, passwords or the keys of a MIFARE Classic. A copy
therefore has the UID of its own tag. A tag needs an NDEF capability container
to take contacts, links and texts; NTAG21x tags have one from the factory.

## Contacts on a phone

An own contact is written as `text/vcard`, followed by the link of its `URL`
line if there is one. Android opens the contact. An iPhone without an app
[reacts to links only](https://developer.apple.com/documentation/corenfc/adding-support-for-background-tag-reading),
so the contact needs a `URL` line for it. An NTAG215 holds 504 bytes, an NTAG216
888 bytes, an NTAG213 144 bytes.
