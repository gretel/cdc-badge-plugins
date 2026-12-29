//! \file
//! \brief The pages of a battle or trade.

use crate::card::Card;
use crate::draw::{level_bar, move_name, BIG_Y, KIND_Y, LAST_Y, NAME_Y, STATS};
use crate::icons::{self, SIDE};
use crate::paint::{
    band, banner, bold, frame, icon, meter, picture, small, small_right, stage, title, Pose,
    CHAR_W, FOOTER_Y, LINE, PAD, SCALE, SIDE_W, SIDE_X, SPRITE_W, W,
};
use crate::rules::{Battle, Creature, Fighter, Hand, Move};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::i18n::{fill, tr_key};
use cdc_badge_plugin::{canvas, Result};

const TOP: i16 = 3;
/// Column between the two sprites.
const MIDDLE_X: i16 = SPRITE_W + 7;
const MIDDLE_W: i16 = W - 2 * MIDDLE_X;
const NAME_H: i16 = LINE + 1;
const BAR_H: i16 = 7;
/// Block of the other side, and the lines below the sprites.
const OTHER_Y: i16 = TOP + 40;
const LAST_ROUND_Y: i16 = TOP + SPRITE_W + 2;
const ROWS_Y: i16 = LAST_ROUND_Y + 13;
/// Columns of a move: value, uses, rounds to wait. The key and a name take 20
/// characters.
const VALUE_X: i16 = PAD + 22 * CHAR_W;
const USES_X: i16 = VALUE_X + 13 * CHAR_W;
const WAIT_X: i16 = USES_X + 3 * CHAR_W;
/// Frames of the three hands.
const HAND_PITCH: i16 = 98;
const HAND_FRAME: i16 = 38;

const HANDS: [&str; 3] = ["rock", "paper", "scissors"];

/// Two creatures that meet, the own one on the left.
pub struct Arena<'a> {
    pub mine: &'a Creature,
    pub theirs: Option<&'a Creature>,
    pub battle: Option<&'a Battle>,
    /// Own side in `battle`.
    pub side: usize,
    /// Own and other choice of the last round.
    pub last: Option<[u8; 2]>,
}

/// What the lines below the creatures show.
pub enum Prompt {
    Hands,
    Moves,
    /// At most three lines.
    Notes(Vec<String>),
}

pub fn arena(arena: &Arena, prompt: &Prompt) -> Result<()> {
    canvas::clear()?;
    let fighter = |side: usize| arena.battle.map(|b| &b.sides[side]);
    let (own, other) = (fighter(arena.side), fighter(1 - arena.side));
    picture(&arena.mine.card, 1, TOP, SCALE, false)?;
    side(arena.mine, own, TOP, true)?;
    if let Some(theirs) = arena.theirs {
        picture(&theirs.card, W - SPRITE_W - 1, TOP, SCALE, true)?;
        side(theirs, other, OTHER_Y, false)?;
    }
    if let Some(line) = last_line(arena) {
        small(PAD, LAST_ROUND_Y, &line)?;
    }
    match (prompt, own) {
        (Prompt::Moves, Some(own)) => moves(arena.mine, own)?,
        (Prompt::Notes(lines), _) => {
            for (line, y) in lines.iter().zip((ROWS_Y..).step_by(LINE as usize)) {
                small(PAD, y, line)?;
            }
        }
        _ => hands()?,
    }
    canvas::commit(false)
}

/// Name, level and hit points of one side; the own name is inverted.
fn side(creature: &Creature, fighter: Option<&Fighter>, y: i16, own: bool) -> Result<()> {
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
    let kind = creature.card.id().kind;
    let Some(fighter) = fighter else {
        icon(icons::kind(kind), MIDDLE_X + 3, y, 1)?;
        let x = MIDDLE_X + 3 + SIDE as i16 + 4;
        return small(x, y + 2, creature.card.kind_name());
    };
    meter(MIDDLE_X, y, MIDDLE_W, BAR_H, fighter.hp, fighter.stats.hp)?;
    let y = y + BAR_H + 2;
    small(
        MIDDLE_X + 3,
        y + 2,
        &format!("{}/{}", fighter.hp, fighter.stats.hp),
    )?;
    // Hit points take at most 7 characters, the values three each.
    let mut x = MIDDLE_X + 3 + 8 * CHAR_W;
    for (on, mark, value) in [
        (fighter.shield > 0, &icons::SHIELD, fighter.shield),
        (fighter.charged > 0, &icons::BOLT, fighter.stats.charge),
    ] {
        if on {
            icon(mark, x, y, 1)?;
            small(x + SIDE as i16 + 2, y + 2, &format!("{}", value))?;
        }
        x += SIDE as i16 + 4 * CHAR_W;
    }
    Ok(())
}

fn last_line(arena: &Arena) -> Option<String> {
    let [own, other] = arena.last?.map(usize::from);
    let [own, other] = if arena.battle.is_some_and(|b| b.rounds > 0) {
        [
            move_name(&arena.mine.card, own),
            move_name(&arena.theirs?.card, other),
        ]
    } else {
        [own, other].map(|i| tr_key(HANDS[i % Hand::ALL.len()]).into())
    };
    Some(fill(
        tr_key("last_round"),
        &[("own", &own), ("other", &other)],
    ))
}

fn hands() -> Result<()> {
    let y = ROWS_Y - 4;
    for ((i, hand), key) in icons::HANDS.iter().enumerate().zip(HANDS) {
        let x = 2 + i as i16 * HAND_PITCH;
        frame(x, y, HAND_FRAME, HAND_FRAME)?;
        icon(hand, x + 3, y + 3, 2)?;
        bold(x + HAND_FRAME + 5, y + 2, &format!("{}", i + 1))?;
        small(x + HAND_FRAME + 5, y + 23, tr_key(key))?;
    }
    Ok(())
}

fn moves(creature: &Creature, own: &Fighter) -> Result<()> {
    let values = [own.stats.strike, own.stats.block, own.stats.charge];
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
            let rounds = format!("{}", own.wait(choice));
            small(WAIT_X, y, &fill(tr_key("wait"), &[("n", &rounds)]))?;
        }
        y += LINE;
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

/// The end of a battle with the creature that won.
pub fn outcome(winner: &Card, o: &Outcome) -> Result<()> {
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
    small(SIDE_X, LAST_Y, tr_key("back_keys"))?;
    canvas::commit(false)
}
