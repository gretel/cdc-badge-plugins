# Creatures

A journal for creature cards: scan them with an MFRC522 reader, look at their
pictures and keep the collection on the badge. Daily battles, training, and battles
and trades with other badges come on top.

The cards and the game come from **MysteryHack**: <https://creaturecards.de>.
This plugin is an independent rebuild for the CDC Badge. MysteryHack neither made
nor endorsed it. It brings no pictures and no names of creatures: they come from the
cards you scan, from trades and, for opponents, from the site of the makers.

It follows the rules of the original 40C3 Creature Companion Badge and can
[battle and trade with one over a cable](#original-badge-over-a-cable).

The badge stays unlocked and awake while the plugin is open, so it uses more battery.
Leave the plugin, or lock the badge with `N` and `Y`, when you are done.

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
| List | `2`, `8` | previous, next creature; the list goes on at its other end |
| List | `4`, `6` | previous, next page |
| List | `Y` | opens the page of the creature |
| List | `3` | menu: my collection, search by name, sort by newest, name, type, event, favourites, level or not fought today, daily battles, load opponents |
| Page | `4`, `6` | previous, next creature |
| Page | `3` | menu: daily battle, battles and trades, team, training |
| Page | `5` | battle values |
| Page | `Y` | menu: picture, favourite, secret text, write to a tag, card details, battle values, battle and trade, delete |
| Page | `N` | back to the list |

In the list a heart marks a favourite, two small cards a traded copy and `!` a card
that is not signed. The symbol at
the top right shows whether the reader is connected, missing or busy. When no reader
is found at the start, a message says so and tells how to connect one. "My
collection" counts creatures, traded copies, events, types, signed cards, scans and
the daily battles that are left, and shows the id of your badge. There is no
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
- A traded copy has no original card data and cannot be written to a tag: a scan of
  that tag would look like a real find.

Writing has not been tested on a real tag yet.

## Storage

The journal holds 413 creatures with pictures and card data. They are in the
plugin's folder on the vFAT partition, up to 7 in each file `pNN[ab].bin`, 472 KiB in
all when the journal is full. The opponents of the daily battles take up to 28 KiB in
the files `oN.bin`. Other files in that folder take room away from the journal. A
change writes a new version of one file and then deletes the old one, so a power loss
costs at most the last change. A damaged creature does not affect the others.

Version 0.2.0 reads the journal of version 0.1.0, also one with more than 413
creatures. Each creature is converted when it changes. Version 0.1.0 cannot read a
converted one.

## Export

The script in [`export`](export/README.md) reads the journal from the badge over USB and
writes one HTML page with all cards in colour, a table or a backup.

## Rules

Levels, stats, genes, types, moves and XP are those of the original badge.

Rock, paper, scissors on the keys `1`, `2`, `3` decides who begins. Then the sides
take turns, one move each, named after the traits of the card:

| Move | Effect | Uses | Cooldown |
|------|--------|------|----------|
| strike | damage, up to 10 % more or less; one strike in ten is critical and does 1.5 times the damage | no limit | none |
| block | adds to the shield, which takes damage first | 8 | 1 own turn |
| charge | makes all later strikes stronger | 5 | 2 own turns |

- The winner gets XP equal to the level of the other creature, the loser half of it.
  The step to level `n` costs `n` XP, the highest level is 100.
- Every 10 levels a creature gets a training point for strike, block, charge or HP.
- Genes add or take some percent of each stat. They follow from the secret text of the
  card, so every copy of a card has the same.
- The types form a circle: Default, Blueprint, CYBER, Nature, Fossil, Ghost, Daemon,
  Fairy. A strike is 12 % stronger against the next type, a block 30 % stronger against
  the third one. In a battle the symbol of the type next to the bar marks the side with
  the advantage.

## Daily battle

Each creature, scanned or traded, can battle the badge once a day for full XP. It
needs a set clock. "Fight" lets you choose the moves, "Let it fight" shows the result
at once, and `Y` then goes on with the next creature. "Daily battles" in the menu of
the list starts with the first creature that is left. Both menus leave the entry out
when today's battles are done. The battle counts as used when it begins; giving up gives
no XP.

The opponent has a level near that of your creature. It is another creature of your
journal, one of 20 creatures the plugin brings along or one from
<https://creaturecards.de>, each about as often as the others. So a single card without
internet is enough.

A battle shows one thing at a time: who appears, the hands, who begins, then each move
and what it does. `Y` or a number goes on at once, `N` jumps to the next choice or the
result.

The 20 creatures are in [`base`](base). Their pictures were made with an AI image model;
`base/make_base.py` packs them after a change.

### Opponents from the site

"Load opponents" in the menu of the list switches WiFi on and loads up to 32 creatures
in the background. When WiFi is already connected while the plugin is open, it does
that by itself. Both happen at most once a day: one request for the page `/index` and
one for each creature, `/api/creature/<id>`, with a pause between them. Each request
holds up the keys for a moment, so the load waits while you press keys.

The requests carry nothing about you, the badge or your collection. As with every web
page, the site sees your IP address. The creatures of the site are opponents only.
Their genes are random, because the site does not tell the secret text. Without
internet the battles use your own creatures and those of the plugin.

## Another CDC Badge

Both badges need version 0.2.0 or newer, open and unlocked, and Bluetooth switched on.
The badge that gets the proposal also needs "Send beacon" (Bluetooth settings) to show
up in the list.

1. Choose "Battle another badge" or "Trade copies with a badge" and pick the badge.
2. The other badge asks whether to accept the message. The first time two badges
   meet, both show a code: compare it and confirm on both.
3. The other side accepts with `Y`; for a battle it first chooses its creature with
   `4` and `6`. The creatures of the team, which has 3 places, come first.

Each message takes a few seconds and shows a short notice of the firmware on the
sending badge. `N` ends a battle or trade after a question. When a message does not
arrive, the plugin tries three times and then asks. Locking a badge or leaving the
plugin ends a battle without XP.

In a battle both badges roll the dice together, so neither can choose or foresee them.
The other badge gets the picture, name, traits, genes and progress of your creature,
but not its secret text.

### Trade

A trade swaps copies one for one; both sides keep their creatures. Each side can only
get what it does not have yet, so with 50 creatures here and 10 others there at most 10
swaps are possible.

1. Both badges show what the other one has and you lack. Pick a creature with `Y`.
2. When both have picked, each badge shows what you give and what you get.
3. After `Y` on both sides each badge stores its copy and returns to the list.

A copy starts at level 1. Its page has two cards in place of the seal and below them the
id of the badge that gave it, six digits that the plugin made up once. The copy can be
traded on; it then carries the id of the badge it was traded from. When you scan the
real card later, the copy becomes a normal find and keeps its number, level and
training.

The badges tell each other the ids of all their creatures, and a copy brings the secret
text and the signature of the card. When the connection breaks at the very last message,
one badge has its copy and the other one does not; nobody loses a creature.

## Original badge over a cable

A cable connects the badge to the 3.5 mm jack of an original Creature Companion Badge
(its firmware [creature-fw](https://codeberg.org/Mysteryhack/creature-fw)):

| SAO port of the CDC Badge | 3.5 mm plug |
|---------------------------|-------------|
| GPIO1 (GPIO 15), through a resistor of about 330 ohm | tip |
| GND | sleeve |
| not connected | ring |

**Never connect headphones, speakers, microphones or other audio devices to this cable
or to the jack of the original badge.** The line carries 3.3 V. The resistor protects
both badges when something is wired wrongly. Leave the 3.3 V pin of the SAO port alone.
The reader can stay on the Grove port or on the I2C pins of the SAO port.

1. Open the battle values of a creature, then "Battle by cable" or "Trade by cable" in
   the menu.
2. On the original badge choose Battle or Trade, a creature and Ready. Trade is there
   only after its code was entered.
3. After three seconds the battle or trade starts. More than one other badge that is
   ready stops the countdown.

Battles count on both badges. A strike that the rules do not allow ends the battle.

In a trade the original badge gives its creature away and replaces it by yours, with its
level and training. This badge keeps your creature and stores the other one as a traded
copy with its level, genes and training. A creature that you already have is refused
before the question. If the last frame is lost, this badge can have the copy while the
original one keeps its creature too.

A sender repeats a frame only when it does not read it back undamaged. When a frame is
damaged for the receiver alone, for example by a loose contact, a battle can stop with
"Status out of sync" on the original badge or wait forever. Start again then.

Not compatible: the codes, the saved files and the USB drive of the original badge.
This has been tested against the original program on a computer, not yet with a real
original badge.

## License

The plugin is GPL-3.0 like this repository. Rules, tables and the protocol of the cable
are ported from [creature-fw](https://codeberg.org/Mysteryhack/creature-fw), commit
6d56a14, Copyright (C) 2026 MysteryHack, GPL-3.0-or-later. The files
`src/genes.rs`, `src/rules.rs`, `src/link.rs` and `src/cable.rs` name their sources.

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
