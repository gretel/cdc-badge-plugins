//! \file
//! \brief The pages of a battle or trade.

use crate::card::Card;
use crate::draw::{level_bar, move_name, BIG_Y, KIND_Y, LAST_Y, NAME_Y, STATS};
use crate::icons::{self, SIDE};
use crate::paint::{
    band, banner, bold, frame, framed, icon, meter, picture, small, small_centred, small_right,
    stage, title, width, wrap, Pose, BAND_H, BANNER_H, BOLD_LINE, BOLD_W, CHAR_W, FOOTER_Y, H,
    LINE, PAD, SCALE, SIDE_W, SIDE_X, SPRITE_W, W,
};
use crate::rules::{Battle, Creature, Fighter, Hand, Move, Played, Stat};
use crate::show::Beat;
use crate::sprite;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::i18n::{fill, tr_key};
use cdc_badge_plugin::{canvas, Result};

/// Tops of the two sprites, the other one in the upper right corner.
const OTHER_SPRITE_Y: i16 = 1;
const OWN_SPRITE_Y: i16 = 17;
const OWN_X: i16 = 1;
const OTHER_X: i16 = W - SPRITE_W - 1;
/// Column between the two sprites with the values of both sides.
const MIDDLE_X: i16 = OWN_X + SPRITE_W + 5;
const MIDDLE_W: i16 = W - 2 * MIDDLE_X;
const OTHER_Y: i16 = 2;
const OWN_Y: i16 = 57;
const NAME_H: i16 = LINE + 1;
const BAR_H: i16 = 7;
/// Free part of the column between the values.
const CENTRE_Y: i16 = 37;
/// Text box across the page, and the lines in it.
const BOX_Y: i16 = 94;
const ROWS_Y: i16 = BOX_Y + 4;
const ROW: i16 = 10;
/// Columns of a move: value, uses, turns to wait. The key and a name take 20
/// characters.
const VALUE_X: i16 = PAD + 21 * CHAR_W;
const USES_X: i16 = VALUE_X + 14 * CHAR_W;
const WAIT_X: i16 = USES_X + 3 * CHAR_W;
/// Hands to choose from.
const HAND_PITCH: i16 = 98;
const HAND_W: i16 = 32;
/// Frame of a hand that is shown.
const HAND_FRAME: i16 = 38;
/// How far a creature jumps to strike, and sinks when it is beaten.
const JUMP: i16 = 16;
const SINK: i16 = 36;

const HANDS: [&str; 3] = ["rock", "paper", "scissors"];

/// Two creatures that meet, the own one on the left.
pub struct Arena<'a> {
    pub mine: &'a Creature,
    pub theirs: Option<&'a Creature>,
    pub battle: Option<&'a Battle>,
    /// Own side in `battle`.
    pub side: usize,
    /// Line about the other creature before the battle.
    pub note: &'a str,
}

/// What the text box asks for.
pub enum Prompt {
    Hands,
    /// It is the own turn.
    Moves,
    /// At most three lines.
    Notes(Vec<String>),
    /// Notes below what each side gives and gets.
    Swap(Vec<String>),
}

pub fn arena(arena: &Arena, prompt: &Prompt) -> Result<()> {
    canvas::clear()?;
    arena.creature(true, Look::Plain)?;
    arena.creature(false, Look::Plain)?;
    arena.values(true)?;
    arena.values(false)?;
    text_box()?;
    match prompt {
        Prompt::Hands => {
            small_centred(W / 2, CENTRE_Y - 6, arena.note)?;
            centre(tr_key("hand_title"), CENTRE_Y + 6)?;
            hands()?;
        }
        Prompt::Moves => {
            let text = tr_key("your_turn");
            let w = text.chars().count() as i16 * BOLD_W + 8;
            band((W - w) / 2, CENTRE_Y, w, BANNER_H, || {
                bold((W - w) / 2 + 4, CENTRE_Y + 3, text)
            })?;
            if let Some(own) = arena.fighter(true) {
                moves(arena.mine, own)?;
            }
        }
        Prompt::Notes(lines) | Prompt::Swap(lines) => {
            if matches!(prompt, Prompt::Swap(_)) {
                small_right(MIDDLE_X + MIDDLE_W, CENTRE_Y - 6, tr_key("you_get"))?;
                small(MIDDLE_X, OWN_Y - LINE, tr_key("you_give"))?;
            }
            rows(lines)?;
        }
    }
    canvas::commit(false)
}

/// Shows one picture of what happens in a battle.
pub fn scene(arena: &Arena, beat: Beat, picture: usize) -> Result<()> {
    canvas::clear()?;
    let name = |own: bool| arena.side(own).map(|c| c.card.name()).unwrap_or_default();
    let is_first = picture == 0;
    let mut looks = [Look::Plain; 2];
    let mut look = |own: bool, look: Look| looks[usize::from(!own)] = look;
    let text = match beat {
        Beat::Meet => {
            look(true, Look::Gone);
            if is_first {
                look(false, Look::Shape);
            }
            say("f_meet", &[("name", &name(false))])
        }
        Beat::Go => say("f_go", &[("name", &name(true))]),
        Beat::Type { own } => type_text(arena, own),
        Beat::Throw(_) if is_first => tr_key("f_ready").into(),
        Beat::Throw(hands) => throw_text(hands, picture > 1, &name(false)),
        Beat::Use { own, choice } => {
            if choice == Move::Strike {
                look(own, Look::Jumping);
            }
            let card = arena.side(own).map(|c| &c.card);
            let choice = card.map(|card| move_name(card, choice as usize));
            let choice = choice.unwrap_or_default();
            say("f_use", &[("name", &name(own)), ("move", &choice)])
        }
        Beat::Effect {
            own,
            played,
            blocked,
        } => {
            if is_first && played.choice == Move::Strike {
                look(!own, Look::Shape);
            }
            effect_text(arena, own, played, blocked)
        }
        Beat::Faint { own } => {
            look(own, if is_first { Look::Sinking } else { Look::Gone });
            say("f_faint", &[("name", &name(own))])
        }
    };
    // The hands take the place of the values, and a creature that jumps covers them.
    let sides = [true, false].into_iter().zip(looks);
    for (own, look) in sides.clone() {
        if look != Look::Gone && !matches!(beat, Beat::Throw(_)) {
            arena.values(own)?;
        }
    }
    for (own, look) in sides {
        arena.creature(own, look)?;
    }
    match beat {
        Beat::Throw(hands) => thrown(if is_first { [0; 2] } else { hands }, is_first)?,
        Beat::Effect {
            own,
            played,
            blocked,
        } => mark(own, played, blocked, is_first)?,
        _ => {}
    }
    text_box()?;
    message(&text)?;
    canvas::commit(false)
}

/// How a creature stands in the arena.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Plain,
    /// Its black shape.
    Shape,
    /// Toward the other one.
    Jumping,
    Sinking,
    Gone,
}

impl Arena<'_> {
    fn side(&self, own: bool) -> Option<&Creature> {
        if own {
            Some(self.mine)
        } else {
            self.theirs
        }
    }

    fn fighter(&self, own: bool) -> Option<&Fighter> {
        let side = if own { self.side } else { 1 - self.side };
        self.battle.map(|b| &b.sides[side])
    }

    fn creature(&self, own: bool, look: Look) -> Result<()> {
        let Some(creature) = self.side(own).filter(|_| look != Look::Gone) else {
            return Ok(());
        };
        let (mut x, mut y) = corner(own);
        let toward = if own { 1 } else { -1 };
        if look == Look::Jumping {
            (x, y) = (x + toward * JUMP, y - toward * JUMP / 2);
            blank(x, y, SPRITE_W, SPRITE_W)?;
        }
        if look == Look::Shape {
            let shape = sprite::silhouette(&creature.card, SCALE, !own);
            return canvas::draw_bitmap(x, y, SPRITE_W, SPRITE_W, &shape);
        }
        if look == Look::Sinking {
            y += SINK;
        }
        picture(&creature.card, x, y, SCALE, !own)?;
        if look == Look::Sinking {
            let ground = y - SINK + SPRITE_W;
            blank(x, ground, SPRITE_W, SINK)?;
            canvas::hline(x, ground - 1, SPRITE_W)?;
        }
        if look == Look::Jumping {
            // Lines behind the jump.
            let back = if own { x - 4 } else { x + SPRITE_W + 3 };
            for (y, w) in [(y + 24, 9), (y + 38, 13), (y + 52, 9)] {
                let left = if own { back - w } else { back };
                canvas::draw_rect(left, y, w, 2, true)?;
            }
        }
        Ok(())
    }

    /// Name, level and hit points of one side; the own name is inverted.
    fn values(&self, own: bool) -> Result<()> {
        let Some(creature) = self.side(own) else {
            return Ok(());
        };
        let y = if own { OWN_Y } else { OTHER_Y };
        let level = format!("{}{}", tr_key("level"), creature.progress.level());
        let columns = (MIDDLE_W / CHAR_W) as usize - level.len() - 1;
        let name: String = creature.card.name().chars().take(columns).collect();
        let line = || {
            small(MIDDLE_X + 3, y + 2, &name)?;
            small_right(MIDDLE_X + MIDDLE_W - 2, y + 2, &level)
        };
        if own {
            band(MIDDLE_X, y, MIDDLE_W, NAME_H, line)?;
        } else {
            line()?;
        }
        let y = y + NAME_H + 2;
        let Some(fighter) = self.fighter(own) else {
            icon(icons::kind(creature.card.id().kind), MIDDLE_X + 3, y, 1)?;
            let x = MIDDLE_X + 3 + SIDE as i16 + 4;
            return small(x, y + 2, creature.card.kind_name());
        };
        let (hp, most) = (fighter.hp, fighter.stats.hp);
        meter(MIDDLE_X, y, MIDDLE_W, BAR_H, hp.into(), most.into())?;
        let y = y + BAR_H + 2;
        small(MIDDLE_X + 3, y + 2, &format!("{}/{}", hp, most))?;
        // Hit points take at most 7 characters, the values three each.
        let mut x = MIDDLE_X + 3 + 8 * CHAR_W;
        let charge = fighter.stats.charge * u16::from(fighter.charges);
        for (mark, value) in [(&icons::SHIELD, fighter.shield), (&icons::BOLT, charge)] {
            if value > 0 {
                icon(mark, x, y, 1)?;
                small(x + SIDE as i16 + 2, y + 2, &format!("{}", value))?;
            }
            x += SIDE as i16 + 4 * CHAR_W;
        }
        Ok(())
    }
}

/// Upper left corner of a sprite.
fn corner(own: bool) -> (i16, i16) {
    if own {
        (OWN_X, OWN_SPRITE_Y)
    } else {
        (OTHER_X, OTHER_SPRITE_Y)
    }
}

fn blank(x: i16, y: i16, w: i16, h: i16) -> Result<()> {
    canvas::set_ink_white(true)?;
    canvas::draw_rect(x, y, w, h, true)?;
    canvas::set_ink_white(false)
}

/// Small text in the free part of the column.
fn centre(text: &str, y: i16) -> Result<()> {
    let w = width(text) + 6;
    band((W - w) / 2, y - 2, w, LINE, || {
        small_centred(W / 2, y, text)
    })
}

// --- Text box ---------------------------------------------------------------

fn text_box() -> Result<()> {
    blank(0, BOX_Y, W, H - BOX_Y)?;
    canvas::draw_rect(0, BOX_Y, W, 2, true)
}

fn rows(lines: &[String]) -> Result<()> {
    for (line, y) in lines.iter().zip((ROWS_Y..).step_by(ROW as usize)) {
        small(PAD, y, line)?;
    }
    Ok(())
}

/// Large text that a key ends, small when it is long.
fn message(text: &str) -> Result<()> {
    let lines = wrap(text, ((W - 2 * PAD) / BOLD_W) as usize);
    if lines.len() <= 2 {
        for (line, y) in lines.iter().zip([BOX_Y + 3, BOX_Y + 3 + BOLD_LINE - 1]) {
            bold(PAD, y, line)?;
        }
    } else {
        rows(&wrap(text, ((W - 2 * PAD) / CHAR_W) as usize - 2))?;
    }
    let (x, y) = (W - 11, H - 7);
    canvas::draw_triangle(x, y, x + 8, y, x + 4, y + 4, true)
}

fn say(key: &str, words: &[(&str, &str)]) -> String {
    fill(tr_key(key), words)
}

/// The stat that is better against the type of the other side.
fn type_text(arena: &Arena, own: bool) -> String {
    let (Some(creature), Some(other)) = (arena.side(own), arena.side(!own)) else {
        return String::new();
    };
    let bonus = [Stat::Strike, Stat::Block].map(|stat| creature.type_bonus(stat, other));
    let place = bonus.iter().position(|bonus| *bonus > 0).unwrap_or(0);
    let bonus = format!("{}", bonus[place]);
    let name = creature.card.name();
    let words = [
        ("name", &name[..]),
        ("stat", tr_key(STATS[place])),
        ("n", &bonus),
    ];
    say("type_bonus", &words)
}

fn hand_name(hand: u8) -> &'static str {
    tr_key(HANDS[usize::from(hand) % HANDS.len()])
}

/// Which hand wins, then who begins.
fn throw_text([own, other]: [u8; 2], is_last: bool, name: &str) -> String {
    let [mine, theirs] = [own, other].map(|hand| Hand::ALL[usize::from(hand) % HANDS.len()]);
    if mine == theirs {
        return say("f_tie", &[("a", hand_name(own))]);
    }
    let is_own = mine.beats(theirs);
    if is_last {
        return if is_own {
            tr_key("f_you_first").into()
        } else {
            say("f_first", &[("name", name)])
        };
    }
    let (winner, loser) = if is_own { (own, other) } else { (other, own) };
    say(
        "f_beats",
        &[("a", hand_name(winner)), ("b", hand_name(loser))],
    )
}

fn effect_text(arena: &Arena, own: bool, played: Played, blocked: u16) -> String {
    let number = |n: u16| format!("{}", n);
    let stats = arena.fighter(own).map(|f| f.stats);
    match played.choice {
        Move::Strike => {
            let key = if played.strike.crit {
                "f_crit"
            } else {
                "f_damage"
            };
            let damage = played.strike.damage - blocked;
            let words = [(blocked, "f_shield"), (damage, key)];
            let words = words.iter().filter(|(n, _)| *n > 0);
            let words = words.map(|(n, key)| say(key, &[("n", &number(*n))]));
            words.collect::<Vec<_>>().join(" ")
        }
        Move::Block => say("f_block", &[("n", &number(stats.map_or(0, |s| s.block)))]),
        Move::Charge => say("f_charge", &[("n", &number(stats.map_or(0, |s| s.charge)))]),
    }
}

// --- Pictures ---------------------------------------------------------------

/// Both hands between the creatures; while they shake one is higher.
fn thrown(hands: [u8; 2], is_shaking: bool) -> Result<()> {
    let lift = if is_shaking { 6 } else { 0 };
    let places = [
        (MIDDLE_X + 6, BOX_Y - HAND_FRAME - 6 - lift),
        (MIDDLE_X + MIDDLE_W - HAND_FRAME - 6, 6 + lift),
    ];
    for (hand, (x, y)) in hands.into_iter().zip(places) {
        frame(x, y, HAND_FRAME, HAND_FRAME)?;
        icon(
            &icons::HANDS[usize::from(hand) % HANDS.len()],
            x + 3,
            y + 3,
            2,
        )?;
    }
    Ok(())
}

/// What a move does, on the creature it does it to.
fn mark(own: bool, played: Played, blocked: u16, is_first: bool) -> Result<()> {
    let is_strike = played.choice == Move::Strike;
    let (x, y) = corner(own != is_strike);
    if is_strike && is_first {
        return burst(x + SPRITE_W / 2, y + SPRITE_W / 2);
    }
    let damage = played.strike.damage - blocked;
    if damage > 0 {
        return tag(x, y, &format!("-{}", damage));
    }
    let sign = if played.choice == Move::Charge {
        &icons::BOLT
    } else {
        &icons::SHIELD
    };
    let side = 3 * SIDE as i16;
    let (x, y) = (x + (SPRITE_W - side) / 2, y + (SPRITE_W - side) / 2);
    blank(x - 5, y - 5, side + 10, side + 10)?;
    frame(x - 5, y - 5, side + 10, side + 10)?;
    icon(sign, x, y, 3)
}

/// Star of a hit. `x`, `y` is its middle.
fn burst(x: i16, y: i16) -> Result<()> {
    /// Points of the star around its middle, outer and inner ones in turn.
    const STAR: [(i16, i16); 16] = [
        (0, -28),
        (6, -13),
        (21, -20),
        (14, -5),
        (30, 0),
        (14, 6),
        (20, 20),
        (6, 13),
        (0, 28),
        (-6, 13),
        (-21, 20),
        (-14, 6),
        (-30, 0),
        (-14, -5),
        (-20, -20),
        (-6, -13),
    ];
    let point = |i: usize| {
        let (dx, dy) = STAR[i % STAR.len()];
        (x + dx, y + dy)
    };
    canvas::set_ink_white(true)?;
    for i in 0..STAR.len() {
        let ((ax, ay), (bx, by)) = (point(i), point(i + 1));
        canvas::draw_triangle(x, y, ax, ay, bx, by, true)?;
    }
    canvas::set_ink_white(false)?;
    for i in 0..STAR.len() {
        let ((ax, ay), (bx, by)) = (point(i), point(i + 1));
        canvas::draw_line(ax, ay, bx, by)?;
    }
    canvas::draw_circle(x, y, 5, true)
}

/// Black label with a number in the middle of a sprite.
fn tag(x: i16, y: i16, text: &str) -> Result<()> {
    let w = text.chars().count() as i16 * BOLD_W + 8;
    let (x, y) = (x + (SPRITE_W - w) / 2, y + (SPRITE_W - BANNER_H) / 2);
    blank(x - 2, y - 2, w + 4, BANNER_H + 4)?;
    band(x, y, w, BANNER_H, || bold(x + 4, y + 3, text))
}

fn hands() -> Result<()> {
    let y = BOX_Y + 2;
    for ((i, hand), key) in icons::HANDS.iter().enumerate().zip(HANDS) {
        let x = 2 + i as i16 * HAND_PITCH;
        icon(hand, x, y, 2)?;
        bold(x + HAND_W + 5, y + 1, &format!("{}", i + 1))?;
        small(x + HAND_W + 5, y + 20, tr_key(key))?;
    }
    Ok(())
}

fn moves(creature: &Creature, own: &Fighter) -> Result<()> {
    let [least, most] = own.strike_range();
    let values = [
        format!("{}-{}", least, most),
        format!("{}", own.stats.block),
        format!("{}", own.stats.charge),
    ];
    let mut y = ROWS_Y;
    small_right(W - PAD, y, tr_key("wait_keys"))?;
    for (i, (choice, value)) in Move::ALL.into_iter().zip(values).enumerate() {
        let key = if own.can(choice) {
            format!("[{}]", i + 1)
        } else {
            "[-]".into()
        };
        small(PAD, y, &format!("{} {}", key, move_name(&creature.card, i)))?;
        small(VALUE_X, y, &format!("{} {}", tr_key(STATS[i]), value))?;
        if let Some(uses) = own.uses(choice) {
            small(USES_X, y, &format!("{}x", uses))?;
        }
        if own.wait(choice) > 0 {
            let turns = format!("{}", own.wait(choice));
            small(WAIT_X, y, &fill(tr_key("wait"), &[("n", &turns)]))?;
        }
        y += ROW;
    }
    Ok(())
}

/// What a battle brought the own creature.
pub struct Outcome {
    pub won: bool,
    pub points: u8,
    pub level: u8,
    pub xp: u8,
    /// Points of the next level, `None` at the highest one.
    pub cost: Option<u8>,
    pub level_up: bool,
    pub can_train: bool,
}

/// The end of a battle with the creature that won. `keys` is the last line.
pub fn outcome(winner: &Card, o: &Outcome, keys: &str) -> Result<()> {
    stage(winner, if o.won { Pose::Shining } else { Pose::Plain })?;
    banner(tr_key(if o.won { "battle_won" } else { "battle_lost" }))?;
    title(SIDE_X, NAME_Y, SIDE_W, &winner.name())?;
    bold(SIDE_X, KIND_Y, &format!("+{} XP", o.points))?;
    if o.level_up {
        small_right(SIDE_X + SIDE_W, KIND_Y + 5, tr_key("level_up"))?;
    }
    let level = format!("{} {}", tr_key("level"), o.level);
    level_bar(SIDE_X, BIG_Y - 6, SIDE_W, &level, o.xp, o.cost)?;
    if o.can_train {
        small(SIDE_X, FOOTER_Y - LINE - 2, tr_key("can_train"))?;
    }
    small(SIDE_X, LAST_Y, keys)?;
    canvas::commit(false)
}

/// Waits for a badge on the cable; `status` tells what is there.
pub fn cable(title: &str, mine: &Card, status: &str) -> Result<()> {
    const X: i16 = PAD + SPRITE_W + 14;
    const PLUG_Y: i16 = 26;
    canvas::clear()?;
    band(0, 0, W, BAND_H, || small(PAD, 3, title))?;
    framed(mine, 3, BAND_H + 4)?;
    // A 3.5 mm plug: handle, sleeve, ring, tip.
    canvas::draw_round_rect(X, PLUG_Y, 34, 18, 3, true)?;
    canvas::draw_rect(X + 34, PLUG_Y + 4, 30, 10, false)?;
    canvas::draw_rect(X + 66, PLUG_Y + 4, 12, 10, false)?;
    canvas::draw_rect(X + 80, PLUG_Y + 4, 8, 10, true)?;
    canvas::draw_triangle(
        X + 88,
        PLUG_Y + 4,
        X + 88,
        PLUG_Y + 13,
        X + 97,
        PLUG_Y + 8,
        true,
    )?;
    small(X + 104, PLUG_Y + 5, tr_key("cable_tip"))?;
    canvas::vline(X + 49, PLUG_Y + 14, 9)?;
    small(X + 28, PLUG_Y + 25, tr_key("cable_sleeve"))?;
    small(X, PLUG_Y + 41, tr_key("cable_wiring"))?;
    small(X, PLUG_Y + 41 + LINE, tr_key("cable_warning"))?;
    bold(PAD, FOOTER_Y - BOLD_LINE - 1, status)?;
    small(PAD, FOOTER_Y, tr_key("back"))?;
    canvas::commit(false)
}
