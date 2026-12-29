# wallet

Shows passes and tickets in the `.pkpass` format of phone wallets, and scanned
codes, as cards with their code. QR, Aztec, PDF417 and Code 128 are drawn on
the badge.

## Import

- **Command line**: `python3 tools/upload.py --put ticket.pkpass --dir data/wallet`
  with the `upload.py` of the firmware repository. Then open the plugin again,
  or send `PLUGIN CMD wallet reload` while it is open.
- **USB drive**: copy the files into the folder `data/wallet`.
- **QR reader**: "Scan code" in the menu opens the plugin `qr_totp`, and the
  next code comes back into the wallet. In the QR reader itself, "Add to wallet"
  in the menu of a code does the same.

File names may hold letters A-Z, digits, `.`, `-` and `_`, at most 64
characters; the wallet shows any other file with a note to rename it. A file
holds at most 1 MB, a bare `pass.json` 64 KiB. The badge gives a plugin 512 KiB for the files it writes,
which counts imported passes too: beyond that, passes still show, but scanned
codes and new names cannot be stored.

## Use

| Screen | Keys |
|--------|------|
| Cards | 2 and 8 select, Y shows the code, 3 opens the menu, N leaves |
| Code | Y shows all fields, 3 opens the menu, N goes back |
| Details | 2 and 8 turn pages, 3 opens the menu, N goes back |

The menu scans a code, opens the details, renames, deletes one pass or all.
Deleting asks first. A new name is kept beside the pass in `names.json`; the
file of the pass does not change.

A pass whose code does not fit the screen, or has an unknown type, opens with
its fields and says why. Large codes, such as those of signed train tickets,
have one pixel per module and need a reader close to the screen.

## Commands

`PLUGIN CMD wallet <command>` while the plugin is open:

| Command | Effect |
|---------|--------|
| `list` | file, code type and name of each pass, separated by tabs |
| `show <file>` | name, fields and content of the code |
| `add <name>\|<text>` | stores a QR code and returns its file |
| `rename <file> <name>` | gives a pass another name |
| `delete <file>` | deletes a pass without asking |
| `reload` | reads the folder again, returns the number of passes |
| `help` | lists the commands |

A reply holds at most 4096 bytes. A longer list is cut and marked as truncated.

## Limits

- The signature of a pass is not checked, and passes are not updated online.
- Passes lie unencrypted on the flash of the badge. The PIN of the badge keeps
  them from its screen and its USB drive.
- Images and colours of a pass are not shown.

## For other plugins

`feature::use_ext_feature("wallet_add", job, action)` offers a code. The job is
UTF-8: `PKBarcodeFormatQR`, `PKBarcodeFormatAztec`, `PKBarcodeFormatPDF417` or
`PKBarcodeFormatCode128`, a line feed, then the content. The wallet asks for a name and reports 0 when the code
is stored, 1 when not.
