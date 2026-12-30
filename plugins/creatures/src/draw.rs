//! \file
//! \brief The pages about one creature, drawn as a trading card, and those of a
//!        find.

use crate::card::{BadgeId, Card};
use crate::icons::{self, SIDE};
use crate::paint::{
    band, banner, bold, frame, framed, icon, kind_icon, label, meter, picture, seal, small,
    small_centred, small_right, stage, title, traded, width, Pose, BAND_H, BANNER_H, BOLD_LINE,
    BOLD_W, CHAR_W, FOOTER_Y, H, LINE, PAD, SCALE_LARGE, SIDE_W, SIDE_X, SPRITE_W, W,
};
use crate::rules::Move;
use crate::store::Entry;
use alloc::format;
use alloc::string::String;
use cdc_badge_plugin::i18n::{fill, tr_key};
use cdc_badge_plugin::{canvas, Result};

/// The card: double frame, header, inner frame of the sprite, column of facts.
const CARD_H: i16 = FOOTER_Y - 3;
const EDGE: i16 = 3;
const HEADER_H: i16 = BAND_H + 4;
const PICTURE_X: i16 = EDGE + 5;
const PICTURE_Y: i16 = EDGE + HEADER_H + 1;
const FACTS_X: i16 = PICTURE_X + SPRITE_W + 4 + 7;
const FACTS_RIGHT: i16 = W - EDGE - 6;

pub const STATS: [&str; 4] = ["strike", "block", "charge", "hp"];

/// Name of a move: the trait of the card, or what the move does.
pub fn move_name(card: &Card, index: usize) -> String {
    card.traits()
        .into_iter()
        .nth(index)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| tr_key(STATS[index]).into())
}

/// `No. 005`.
pub fn number_text(number: usize) -> String {
    fill(tr_key("number"), &[("n", &format!("{:03}", number))])
}

/// Empties the page and draws the frame, the header and the sprite of a card.
fn card_page(card: &Card, number: usize) -> Result<()> {
    canvas::clear()?;
    frame(0, 0, W, CARD_H)?;
    let number = number_text(number);
    let name = card.name();
    band(EDGE, EDGE, W - 2 * EDGE, HEADER_H, || {
        kind_icon(card.id().kind, EDGE + 4, EDGE + 3)?;
        small_right(FACTS_RIGHT, EDGE + 5, &number)?;
        let x = EDGE + 4 + SIDE as i16 + 6;
        let room = FACTS_RIGHT - width(&number) - CHAR_W - x;
        if name.chars().count() as i16 * BOLD_W <= room {
            bold(x, EDGE + 1, &name)
        } else {
            small(x, EDGE + 5, &name)
        }
    })?;
    framed(card, PICTURE_X, PICTURE_Y)
}

fn rule(y: i16) -> Result<()> {
    canvas::hline(FACTS_X, y, FACTS_RIGHT - FACTS_X)
}

fn ids(card: &Card) -> String {
    let id = card.id();
    let (event, number) = (format!("{:04X}", id.event), format!("{:04X}", id.creature));
    fill(tr_key("ids"), &[("event", &event), ("card", &number)])
}

/// What the collector wants to know. `found` is the time of the first scan.
pub fn detail(entry: &Entry, found: &str, number: usize) -> Result<()> {
    /// Middle of the seal and of the words below it.
    const SEAL_X: i16 = FACTS_RIGHT - 5 * CHAR_W;
    let card = &entry.creature.card;
    card_page(card, number)?;
    let below = PICTURE_Y + SPRITE_W + 6;
    small_centred(PICTURE_X + SPRITE_W / 2 + 2, below, card.kind_name())?;
    let mut y = PICTURE_Y;
    for (i, _) in Move::ALL.into_iter().enumerate() {
        label(FACTS_X, y, &move_name(card, i))?;
        y += LINE + 4;
    }
    match (entry.giver(), entry.genuine) {
        (Some(giver), _) => {
            traded(SEAL_X, PICTURE_Y + 14)?;
            let badge = giver.text().unwrap_or_else(|| tr_key("traded").into());
            small_centred(SEAL_X, PICTURE_Y + 36, &badge)?;
        }
        (_, None) => {}
        (_, Some(true)) => seal(SEAL_X, PICTURE_Y + 14)?,
        (_, Some(false)) => small_centred(SEAL_X, PICTURE_Y + 18, tr_key("not_signed"))?,
    }
    rule(y + 1)?;
    y += 6;
    let (since, scans) = match entry.giver() {
        Some(giver) => ("traded_at", given_by(giver)),
        None => {
            let scans = format!("{}", entry.scans);
            ("first_scan", fill(tr_key("scans"), &[("n", &scans)]))
        }
    };
    small(FACTS_X, y, &fill(tr_key(since), &[("date", found)]))?;
    small(FACTS_X, y + LINE, &scans)?;
    if entry.original().is_some_and(|o| !o.is_complete()) {
        small_right(FACTS_RIGHT, y + LINE, tr_key("incomplete"))?;
    }
    small(FACTS_X, y + 2 * LINE, &ids(card))?;
    if entry.favourite {
        let x = FACTS_RIGHT - SIDE as i16;
        icon(&icons::HEART, x, y + 2 * LINE - 1, 1)?;
    }
    small(PAD, FOOTER_Y, tr_key("detail_keys"))?;
    canvas::commit(false)
}

/// Which badge a traded creature came from.
pub fn given_by(giver: BadgeId) -> String {
    match giver.text() {
        Some(badge) => fill(tr_key("from_badge"), &[("id", &badge)]),
        None => tr_key("from_unknown").into(),
    }
}

/// Level, stats and battles of a creature. `daily` is the key of the words about its
/// battle today.
pub fn values(entry: &Entry, number: usize, daily: &str) -> Result<()> {
    let creature = &entry.creature;
    let (card, progress, stats) = (&creature.card, &creature.progress, creature.stats());
    card_page(card, number)?;
    let below = PICTURE_Y + SPRITE_W + 6;
    small_centred(PICTURE_X + SPRITE_W / 2 + 2, below, tr_key(daily))?;
    let level = format!("{} {}", tr_key("level"), progress.level());
    level_bar(
        FACTS_X,
        PICTURE_Y + 1,
        FACTS_RIGHT - FACTS_X,
        &level,
        progress.xp(),
        progress.next_level_cost(),
    )?;
    let mut y = PICTURE_Y + 20;
    rule(y)?;
    y += 6;
    let values = [stats.strike, stats.block, stats.charge, stats.hp];
    for (i, (stat, value)) in STATS.into_iter().zip(values).enumerate() {
        if i < Move::ALL.len() {
            small(FACTS_X, y, &move_name(card, i))?;
        }
        small_right(FACTS_RIGHT, y, &format!("{} {}", tr_key(stat), value))?;
        y += LINE;
    }
    // The hit points leave the left half of their line free.
    let counts = [entry.wins, entry.losses].map(|n| format!("{}", n));
    let [won, lost] = &counts;
    let counts = [("won", won.as_str()), ("lost", lost.as_str())];
    small(FACTS_X, y - LINE, &fill(tr_key("counts"), &counts))?;
    rule(y)?;
    if entry.in_team {
        small_right(FACTS_RIGHT, y + 6, tr_key("in_team"))?;
    }
    if progress.open_training() > 0 {
        small(FACTS_X, y + 6, tr_key("can_train"))?;
    }
    small(PAD, FOOTER_Y, tr_key("values_keys"))?;
    canvas::commit(false)
}

/// Level in bold, a bar for the points toward the next one, and the points.
pub fn level_bar(x: i16, y: i16, w: i16, level: &str, xp: u8, cost: Option<u8>) -> Result<()> {
    bold(x, y + 1, level)?;
    let left = x + level.chars().count() as i16 * BOLD_W + 6;
    let (cost, points) = match cost {
        Some(cost) => (cost, format!("{}/{}", xp, cost)),
        None => (xp, tr_key("level_max").into()),
    };
    small(left, y, &format!("XP {}", points))?;
    // The highest level has a full bar.
    let (value, max) = if cost == xp { (1, 1) } else { (xp, cost) };
    meter(left, y + 9, x + w - left, 6, value.into(), max.into())
}

/// Waits for a tag to write, or writes it.
pub fn write(card: &Card, number: usize, writing: bool) -> Result<()> {
    card_page(card, number)?;
    let text = tr_key(if writing { "writing" } else { "hold_target" });
    for (line, y) in text
        .lines()
        .zip((PICTURE_Y + 16..).step_by(LINE as usize + 1))
    {
        small(FACTS_X, y, line)?;
    }
    if !writing {
        small(PAD, FOOTER_Y, tr_key("back"))?;
    }
    canvas::commit(false)
}

/// For a creature that cannot be read.
pub fn missing() -> Result<()> {
    canvas::clear()?;
    small_centred(W / 2, H / 2 - LINE, tr_key("damaged"))?;
    small(PAD, FOOTER_Y, tr_key("back"))?;
    canvas::commit(false)
}

/// The sprite as large as the screen allows.
pub fn full(card: &Card) -> Result<()> {
    let side = SPRITE_W / 2 * SCALE_LARGE as i16;
    canvas::clear()?;
    frame((W - side) / 2 - 4, (H - side) / 2 - 4, side + 8, side + 8)?;
    picture(card, (W - side) / 2, (H - side) / 2, SCALE_LARGE, false)?;
    canvas::commit(true)
}

/// Lines next to the stage.
pub const NAME_Y: i16 = 3 + BANNER_H + 5;
pub const KIND_Y: i16 = NAME_Y + 2 * BOLD_LINE + 3;
pub const BIG_Y: i16 = KIND_Y + 2 * SIDE as i16 + 4;
pub const LAST_Y: i16 = H - 11;

/// A card that is new in the collection. `hidden` shows only its shape.
pub fn new_find(card: &Card, number: usize, hidden: bool) -> Result<()> {
    stage(card, if hidden { Pose::Hidden } else { Pose::Shining })?;
    banner(tr_key("new_find"))?;
    if !hidden {
        name_and_kind(card)?;
        bold(SIDE_X, BIG_Y, &number_text(number))?;
        small(SIDE_X, BIG_Y + BOLD_LINE, tr_key("of_collection"))?;
        small(SIDE_X, LAST_Y, &ids(card))?;
    }
    canvas::commit(false)
}

/// The real card of a creature that was only traded before.
pub fn upgraded(card: &Card, number: usize) -> Result<()> {
    stage(card, Pose::Shining)?;
    banner(tr_key("upgraded"))?;
    name_and_kind(card)?;
    bold(SIDE_X, BIG_Y, &number_text(number))?;
    small(SIDE_X, BIG_Y + BOLD_LINE, tr_key("was_traded"))?;
    small(SIDE_X, LAST_Y, &ids(card))?;
    canvas::commit(false)
}

/// A copy that just came from another badge.
pub fn new_copy(card: &Card, number: usize, giver: BadgeId) -> Result<()> {
    stage(card, Pose::Shining)?;
    banner(tr_key("new_copy"))?;
    name_and_kind(card)?;
    bold(SIDE_X, BIG_Y, &number_text(number))?;
    small(SIDE_X, BIG_Y + BOLD_LINE, tr_key("of_collection"))?;
    small(SIDE_X, LAST_Y, &given_by(giver))?;
    canvas::commit(false)
}

/// A card that was scanned before. `since` is the day of the first scan.
pub fn seen_again(entry: &Entry, since: &str) -> Result<()> {
    let card = &entry.creature.card;
    stage(card, Pose::Plain)?;
    banner(tr_key("seen_again"))?;
    name_and_kind(card)?;
    let scans = format!("{}x", entry.scans);
    let fonts = [canvas::FONT_BOLD_18PT, canvas::FONT_BOLD_12PT];
    let room = SIDE_W - 12 * CHAR_W;
    canvas::set_font(canvas::pick_font_that_fits(&scans, room, &fonts)?)?;
    canvas::draw_text(SIDE_X, BIG_Y + 23, &scans)?;
    small_right(SIDE_X + SIDE_W, BIG_Y + 5, tr_key("known_since"))?;
    small_right(SIDE_X + SIDE_W, BIG_Y + 5 + LINE, since)?;
    canvas::commit(false)
}

fn name_and_kind(card: &Card) -> Result<()> {
    title(SIDE_X, NAME_Y, SIDE_W, &card.name())?;
    icon(icons::kind(card.id().kind), SIDE_X, KIND_Y, 2)?;
    bold(SIDE_X + 2 * SIDE as i16 + 6, KIND_Y + 5, card.kind_name())
}
