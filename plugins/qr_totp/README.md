# qr_totp (QR reader)

Reads QR codes, other matrix codes and barcodes with a GM60 or GM6x UART barcode
scanner (Hangzhou Grow) on the Grove pins. Keeps the last 50 codes, shows them as
text or as a QR code, saves contacts to the badge's received vCards, and adds
`otpauth://totp/` codes to the badge's 2FA store.

## Codes

All types are on at the same time; the scanner tells them apart:

- QR, Data Matrix, PDF417
- EAN-13, EAN-8, UPC-A, UPC-E, Code 128 (also GS1-128), Code 39, Code 93, Codabar,
  Interleaved 2 of 5 (from 4 digits on)

The scanner cannot read Aztec codes, for example those on many train tickets, nor
MaxiCode. The list names the type of a code with plain text ("EAN-13: 4006381333931");
a link, contact, WiFi or 2FA code works the same in every type. EAN-13, EAN-8 and
UPC-A are known by length and check digit, the other barcodes show as "Barcode",
because the scanner mixes up their types. The parts of a GS1 code stand on lines of their own.
Text that is not UTF-8 is read as Latin-1.

## Wiring

The scanner talks 3.3 V TTL UART, 9600 8N1, and draws less than 70 mA, so it
runs from the badge's 3.3 V. Either the Grove port J4 or the same signals on
the Raspberry Pi header J3:

| Scanner (MX1.0, 4 pin) | Badge                                  |
|------------------------|----------------------------------------|
| 1 GND                  | GND (header pin 34, Grove pin 1)       |
| 2 RXD                  | GV0 = GPIO 2 (header pin 32, Grove 4)  |
| 3 TXD                  | GV1 = GPIO 3 (header pin 33, Grove 3)  |
| 4 VCC                  | 3V3 (header pin 17, Grove 2 with JP1 at 3.3 V) |

The header pins labelled TX/RX (8/10) are the console UART, not the Grove
signals. If the title says "no scanner", check the wiring first: RXD and TXD may
be swapped. "Receive only" means that codes arrive but the scanner does not get
commands: RXD is not connected, or another plugin holds GPIO 2.

While another plugin drives GPIO 2 (for example an LED strip of `grove_led`),
the plugin opens the port for receiving only. It still reads codes, but cannot
apply settings, and a scanner that was switched off stays off. Leave the
scanner's RXD unconnected when a strip shares the port.

## Use

The scanner reads by itself while the plugin is open; the title shows its state
(connecting, ready, paused). The list holds the scans only, the newest on top;
a code that is in the list already moves to the top with its new time. Y on an
entry opens its menu:

- **Show text**: time of the scan (when the clock is set) and the content.
  WiFi and contact codes show as named fields, everything else as scanned.
  Long codes have several pages.
- **Show as QR code**: the content as a QR code, whatever type was scanned; up to QR version 20, which is 858 bytes of text.
- **Add to wallet**: hands the code to the plugin `wallet`, which asks for a
  name. Not offered for 2FA codes, nor for any text with `otpauth` or `secret=`.
- **Save contact**: see below.
- **Add to 2FA**: see below.
- **Delete**.

Key 3 opens the menu of the list: pause or wake the scanner, scanner settings,
delete all (asks first).

In continuous mode the scanner reads a code again and again while it stays in
front of it. The plugin handles it once: no second entry, message, blink or
write to the flash until the scanner has not seen it for 5 s. The same holds for
up to four codes in front of the scanner at a time.

### Codes for the wallet

"Scan code" in the plugin `wallet` opens the reader. The next code that may go
to the wallet opens it again with the code; it stays in the list here too.

PDF417 stays PDF417. Barcodes show in the wallet as Code 128 and Data Matrix as
QR, because passes know no other types: the content is the same, but a gate that
asks for the original type does not take them.

The wallet stores a code complete and unencrypted, also the password of a
`WIFI:` code.

### Contacts

vCard 2.1, 3.0 and 4.0 and MECARD codes can be saved as a received vCard,
after a confirmation. The badge stores vCard 4.0 with at most 767 bytes, so
the plugin converts the card and keeps name, organisation, phone, mail, URL,
title, chat, address and note, in this order until the card is full. The
confirmation names what is left out, for example `PHOTO`. A card that is
stored already byte for byte is not added again; the same person with other
data becomes a second card. The badge's own card is never read or changed.

### 2FA codes

A scanned `otpauth://totp/` code appears in the list like any other, as "2FA
code for" its account. Nothing is added by the scan itself, also when the scan
opened the plugin. "Show text" shows issuer, account, digits, period and
algorithm, never the secret.

"Add to 2FA" is the first item of the entry's menu. The firmware then shows
issuer and account on its own screen, asks for **Y** and the badge PIN, and
stores the account. A message says "Account added", or why it was not added:
declined, PIN blocked, or "Exists already or failed" (an account with the same
issuer and name is stored already). After an add that did not go through, the
firmware refuses the next one for 10 s.

The secret is kept in RAM only, until the account is added, for at most 2
minutes, and never after closing the plugin. The entry then says "2FA code
added" or "2FA code expired, scan again".

Refused with a message: `otpauth://hotp/` codes (the badge stores TOTP only)
and `otpauth-migration://` codes (Google Authenticator export).

### Scanner settings

The menu on key 3 pauses the scanner and wakes it again; opening the plugin
always starts it. The same menu opens the settings, laid out like those of `grove_led`. Each
change applies at once and is stored, so the ring shows an effect or colour as
soon as it is picked; the list stays open to try the next one.

| Setting | Values |
|---------|--------|
| LED ring | on, off; the reading light and the light on success stay |
| Effect | rainbow, HAL 9000 (slow red), breathing, fixed colour, light off |
| Colour | red, green, blue, yellow-green, cyan, magenta, white: all the lamps can mix, because red, green and blue are only on or off. Picking one selects the fixed colour, unless the ring is breathing |
| Speed | 1 to 100 %, 6 s to 2 s per lamp; for rainbow and breathing |
| Brightness | 1 to 99 %; only with the fixed colour |
| Light on success | on, off |
| Screen blinks on scan | on (default), off: the screen light blinks once for every accepted scan |
| Reading light | while reading, off, always |
| Ring while paused | off (default), on |
| Plugin closed | scanner off (default), light only, ready to scan, leave as it is |
| Automatic sleep | off (default), after 3 s, 30 s, 2 min or 5 min without activity |

"Light off" turns off every light, also the reading light and the light on
success, while the scanner goes on scanning. Codes on a screen need no light;
codes on paper are harder to read in the dark.

The scanner fades every animated ring. The fixed colour is its reading light,
which stays on as long as that effect is selected, whatever the setting
"Reading light" says.

The ring is lit only while the scanner reads. "Ring while paused" and "light
only" therefore keep it reading with the chosen effect: this saves no power,
and the light on success still reacts to codes. During a pause the
plugin throws these codes away and overwrites them; with the plugin closed
nobody receives them. With the ring switched off or "light off", both rest the
scanner instead.

"Leave as it is" leaves the scanner reading when the plugin closes.

Automatic sleep is a function of the scanner, and it turns the ring off. It
applies while the plugin is open, while the scanner rests in a pause and with
"scanner off". How much current it saves and whether a sleeping scanner still
reads codes is not known, so it does not apply to "ready to scan", nor where
only the ring stays on. A register command wakes the scanner: pause and wake
it, or open the plugin again.

"Ready to scan" keeps the scanner reading with a dark ring after the plugin
closes. It costs battery. See [Start by a scan](#start-by-a-scan).

When the plugin closes, it saves the settings in the scanner, so that they
outlast a loss of power and "ready to scan" works on after the scanner was
unplugged. It writes the scanner's flash only when a setting changed or the
scanner did not have them, for example a new one: open and close the plugin once
after connecting it. The scanner always saves all its registers together, also
those that somebody else changed. To get the factory settings back, scan the code
"Reset" of the manual (section 2.3) and do not open the plugin afterwards.

## Start by a scan

With "Plugin closed" set to "ready to scan", a scan opens the plugin.
After every install or update open the plugin once and confirm its permissions; until
then the badge ignores the scanner.

- **Badge unlocked**: the plugin opens and handles the scan. While another
  plugin or a text input is in front, "QR code scanned" shows and the plugin opens
  afterwards.
- **Badge locked**: an alert says that a code was scanned, never which one. Y
  opens the PIN entry, and after the PIN the plugin opens; N drops the scan. The
  scan waits for 2 minutes.
- **Badge asleep**: the first read only wakes the badge. Hold the code in front
  of the scanner until it reads it a second time, about 1 s later.
- After three scans without an unlock the badge ignores the scanner until it is
  unlocked.
- A code still in front of the scanner when the plugin closes does not open it
  again; take it away for 2 s to scan the same code once more.
- "Leave as it is" also starts the plugin when the scanner was reading as it
  closed. "Light only" does not: the scanner then sends its scans without the
  length header, which the firmware ignores.

The firmware listens on the scanner's TXD line only, so this also works while an
LED strip uses GPIO 2. The entry of a scan that waited shows the time the plugin
opened. The permission page names the start by a scan, and the plugin's menu
(key 3 in the plugin list) switches it off.

## Storage

Each entry is one record in the plugin's NVS namespace, written once per new
scan. The list holds at most 50 entries and 48 KiB of text; the oldest go
first. Not stored:

- `otpauth` codes, and any text that contains `otpauth` or `secret=`. They
  are in the list until the plugin closes.
- The password of a `WIFI:` code. It could be read from the flash, and the
  badge does not need it to connect. While the plugin is open the entry is
  complete; afterwards it shows the network without the password and can no
  longer be shown as a QR code.

Everything else is stored as scanned and unencrypted, also a URL with an
access token in it. Delete such an entry.

## Scanner protocol

The plugin reads the stored scans and sends its settings in small steps, one
command per tick, while the page is already there with "connecting". Scans that arrive meanwhile wait in the port. Only on closing does it
wait for the replies, for at most half a second.

On opening, the plugin sets UTF-8 output (register 0x0D bits 3-2) and a length
header (0x60 bit 7), so a code with line breaks arrives as one scan: 0x03 or
0x04, two bytes length (high byte first), data. A scanner that does not answer
to register commands still works: its scans end after 500 ms without data (300
ms behind a CR or LF).

- **ECI escape.** A QR code with an ECI segment (often ECI 26, UTF-8) comes
  out of the scanner with the AIM escape `\000026` in front and every
  backslash doubled. The plugin removes the escape and undoes the doubling.
- **Missing "o".** With such a code the GM60 was seen to send `tpauth://`
  instead of `otpauth://`; the plugin puts the `o` back.
- Bytes before the scheme of an `otpauth` code (for example a byte order mark)
  are skipped.

## Security

- The plugin needs `key_access`. The firmware warns about it a second time
  when the plugin is started first, and asks for Y and the badge PIN at
  every single add. The plugin can add TOTP accounts only; it never sees a
  stored secret or a generated code.
- An `otpauth` URI stays in RAM until the account is added, at most 2 minutes,
  and is never shown. The plugin overwrites its receive buffer, the URIs and
  the list when it closes. Rejected URIs show their parameter names only.
  Texts prepared for the screen, such as a WiFi password shown on request, are
  freed but not overwritten.
- Locking the badge closes the plugin; nothing of the list shows on the lock
  screen.
- Anyone who can photograph the QR code has the secret, as with any phone
  import.

## Capabilities

`grove`, `uart`, `key_access`, `vcard`. Needs firmware with host API level
0.9.4.

## Code

`app.rs` is the badge side. The other modules are pure and have host tests:
`scanner.rs` (register commands), `session.rs` (sends them one by one), `collect.rs` (byte stream to scans),
`scan.rs` (otpauth), `kind.rs` (type, title, what may be stored),
`contact.rs`, `history.rs` (list and records), `settings.rs`, `text.rs`,
`repeat.rs`. Every scan goes through `intake()` in `app.rs`, which takes the
bytes and the time of arrival and does not depend on the UART.
