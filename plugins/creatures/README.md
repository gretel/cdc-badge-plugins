# Creatures

A journal for creature cards: scan them with an MFRC522 reader, look at their
pictures and keep the collection on the badge. Training, battles and trades with
another badge come on top.

The cards and the game come from **MysteryHack**: <https://creaturecards.de>.
This plugin is an independent rebuild for the CDC Badge. MysteryHack neither made
nor endorsed it. It brings no pictures and no names of creatures: both come from
the cards you scan. It does not battle or trade with the original Creature
Companion Badge.

## Reader

The reader and its wiring are those of the
[RFID reader](../rfid/README.md#wiring) plugin: an M5Stack RFID unit on the Grove
port, or an MFRC522 on the expansion bus. Only one plugin can use the Grove port
at a time.

Cards are NTAG216 or compatible tags.

## Journal

Hold a card to the reader while the list or a creature is on the screen. A new find
shows as a black shape first and then with its number in your collection. A known
creature tells since when you have it and how often you scanned it. Any key opens the
page of the creature. The numbers follow the order of the finds and stay when a creature is deleted.

A few moments later the plugin has checked the signature of the organisers. A signed
card gets a seal; one without a valid signature shows "not signed" and works all the
same.

| Where | Key | What it does |
|-------|-----|--------------|
| List | `2`, `8` | previous, next creature |
| List | `4`, `6` | previous, next page |
| List | `Y` | opens the page of the creature |
| List | `3` | menu: my collection, search by name, sort by newest, name, type, event, favourites or level |
| Page | `4`, `6` | previous, next creature |
| Page | `5` | battle values |
| Page | `Y` | menu: picture, favourite, secret text, write to a tag, card details, battle values, battle and trade, delete |
| Page | `N` | back to the list |

In the list a heart marks a favourite and `!` a card that is not signed. The symbol at
the top right shows whether the reader is connected, missing or busy. "My
collection" counts creatures, events, types, signed cards and scans. There is no
public list of all cards, so the plugin cannot tell which ones you miss.

## Card details and copies

With each creature the plugin stores its whole card: every readable page, the
UID, the chip version, the signature of the chip maker and the counter. "Card
details" shows them. When a card was taken away too early its page says "card
incomplete"; another scan adds the rest.

"Write to a tag" puts the creature on another tag. MysteryHack
[recommends](https://creaturecards.de/docs/nfc) a blank NTAG216 for copies. The
plugin shows the kind and UID of the tag, says so when it is the original card, and
writes only after `Y`. It writes the user pages 4 to 225 and reads each one back.

- Not copied: UID, counter, lock bytes, capability container, configuration,
  password and with them the write protection.
- Smaller tags such as NTAG213 and NTAG215 and tags of an unknown model are refused
  before anything is written.
- A creature received by trade has no original card data. Its copy is rebuilt from
  the creature.

Writing has not been tested on a real tag yet.

## Storage

The journal holds 434 creatures with pictures and card data. They are in the
plugin's folder on the vFAT partition, up to 7 in each file `pNN[ab].bin`, 496 KiB in
all when the journal is full. Other files in that folder take room away from it. A
change writes a new version of one file and then deletes the old one, so a power loss
costs at most the last change. A damaged creature does not affect the others.

## Export

The script in [`export`](export/README.md) reads the journal from the badge over USB and
writes one HTML page with all cards in colour, a table or a backup.

## Battle

The team has 3 places. Its creatures come first when you choose one for a battle. A
creature gets a training point every 10 levels for strike, block, charge or HP. Both
are in the menu "Battle and trade".

Rock, paper, scissors on the keys `1`, `2`, `3` decides who acts first. Then each
side chooses one of three moves per round, named after the traits of the card:

| Move | Effect | Uses | Cooldown |
|------|--------|------|----------|
| strike | damage | no limit | none |
| block | a shield that takes damage | 8 | 1 round |
| charge | the next two strikes are stronger | 5 | 2 rounds |

The winner gets XP equal to the level of the other creature, the loser half of it.
Level `n` costs `n` XP, the highest level is 100. A practice battle against a
creature of your own journal gives half the XP, rounded up.

Uses, cooldowns, XP and levels follow the [rules](https://creaturecards.de/docs).
The formulas for stats, damage, shield, genes and practice XP are not published, so
the ones here are our own (`src/rules.rs`); results differ from the original badge.

## Another badge

Both badges need this plugin, open and unlocked, and Bluetooth switched on. The
badge that gets the proposal also needs "Send beacon" (Bluetooth settings) to show
up in the list.

1. Choose "Battle another badge" or "Trade with another badge" and pick the badge.
2. The other badge asks whether to accept the message. The first time two badges
   meet, both show a code: compare it and confirm on both.
3. The other side chooses its creature with `4` and `6` and accepts with `Y`.
4. The badges take turns. No more questions appear while both stay unlocked.

Each message takes a few seconds and shows a short notice of the firmware on the
sending badge. `N` gives up after a question. When a message does not arrive, the
plugin tries three times and then asks. Locking a badge or leaving the plugin ends
the battle without XP.

A trade needs a second `Y` on both sides. Each badge stores the new creature
before the other one removes it, so a broken connection can leave a creature on
both badges but never loses one.

In a battle the other badge gets the picture, name, traits and progress of your
creature, but not its secret text. A trade sends the picture, texts and
signature as soon as it is proposed or accepted, before the second `Y`, but not the
UID and the other data of the original card.

## License

The card format, type names, palettes and the public key come from
[creature-code](https://codeberg.org/Mysteryhack/creature-code):

> MIT License
>
> Copyright (c) 2026 Mysteryhack
>
> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.
