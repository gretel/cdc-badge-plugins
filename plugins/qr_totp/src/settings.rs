//! \file
//! \brief The user's scanner settings, their storage form and the register
//!        values that apply them. Pure, host-testable.

use crate::code;
use crate::scanner;
use crate::session::Op;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::RangeInclusive;

/// Effect of the seven lamps around the lens. The scanner runs it by itself:
/// it steps through the lamps and fades each one in and out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// One colour per lamp at [`Settings::speed`].
    Rainbow,
    /// A slow red eye.
    Hal,
    /// All lamps in [`Settings::color`] at [`Settings::speed`].
    Breathing,
    /// A steady light in [`Settings::color`] at [`Settings::brightness`]. It
    /// is the reading light, which stays on for it.
    Fixed,
    /// No light at all, neither while reading nor on success, also while the
    /// plugin is closed.
    Dark,
}

/// What the scanner does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Duty {
    /// Reads codes for the open plugin, with the ring.
    Scanning,
    /// Reads nothing, all lights off.
    Resting,
    /// Reads codes while the plugin is closed, with a dark ring.
    Ready,
    /// Shows the ring only. The scanner has no light without reading, so it
    /// goes on and nobody uses its scans.
    Lit,
}

/// Light on the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadingLight {
    Off,
    WhileReading,
    Always,
}

/// A value a list offers and its key in the i18n table.
type Choice<T> = (T, &'static str);

const EFFECTS: [Choice<Effect>; 5] = [
    (Effect::Rainbow, "v_rainbow"),
    (Effect::Hal, "v_hal"),
    (Effect::Breathing, "v_breathing"),
    (Effect::Fixed, "v_fixed"),
    (Effect::Dark, "v_dark"),
];
const LIGHTS: [Choice<ReadingLight>; 3] = [
    (ReadingLight::WhileReading, "v_reading"),
    (ReadingLight::Off, "v_off"),
    (ReadingLight::Always, "v_always"),
];

/// The scanner while the plugin is closed; `None` leaves it as it is.
const CLOSED: [Choice<Option<Duty>>; 4] = [
    (Some(Duty::Resting), "v_scanner_off"),
    (Some(Duty::Ready), "v_ready"),
    (None, "v_leave"),
    (Some(Duty::Lit), "v_light_only"),
];
/// Idle time before the automatic sleep in 100 ms, 0 for no sleep.
const SLEEPS: [Choice<u16>; 5] = [
    (0, "v_off"),
    (30, "v_3s"),
    (300, "v_30s"),
    (1200, "v_2min"),
    (3000, "v_5min"),
];
/// Sleep registers: the bit that turns it on, and the scanner's own value.
const SLEEP_ON: u16 = 0x8000;
const NO_SLEEP: u16 = 0x012C;

/// A lamp is a nibble: on, red, green, blue.
const RED: u8 = 0xC;
const GREEN: u8 = 0xA;
const BLUE: u8 = 0x9;
const YELLOW: u8 = 0xE;
const CYAN: u8 = 0xB;
const MAGENTA: u8 = 0xD;
const WHITE: u8 = 0xF;
const DARK: u8 = 0;
/// Every colour a lamp can mix.
const COLORS: [Choice<u8>; 7] = [
    (RED, "v_red"),
    (GREEN, "v_green"),
    (BLUE, "v_blue"),
    (YELLOW, "v_yellow"),
    (CYAN, "v_cyan"),
    (MAGENTA, "v_magenta"),
    (WHITE, "v_white"),
];
/// Values of [`Settings::speed`] in percent.
pub const SPEEDS: RangeInclusive<u8> = 1..=100;
const SPEED_PRESET: u8 = 50;
/// Time per lamp in 100 ms: at no speed, and what full speed takes off it.
const SLOWEST_TIME: u16 = 60;
const SPEED_SPAN: u16 = 40;
const HAL_TIME: u8 = 30;
const FIXED_TIME: u8 = 255;
const DARK_TIME: u8 = 5;

/// Values of [`Settings::brightness`], which are those of the register.
pub const BRIGHTNESSES: RangeInclusive<u8> = 1..=99;
const BRIGHTNESS_FULL: u8 = 99;

/// Mode register: light on success, reading light (bits 3-2), mode (bits 1-0).
const MODE_SUCCESS_LIGHT: u8 = 0x80;
const MODE_LIGHT_SHIFT: u8 = 2;
const MODE_CONTINUOUS: u8 = 0x02;
/// Reads on command only, no reading light.
const MODE_IDLE: u8 = 0x81;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// The ring is on while the plugin is open.
    pub ring: bool,
    pub effect: Effect,
    /// Lamp value of the breathing and the fixed ring.
    pub color: u8,
    /// Speed of the rainbow and the breathing ring in percent.
    pub speed: u8,
    /// Brightness of the fixed ring in percent.
    pub brightness: u8,
    pub success_light: bool,
    /// The screen blinks when a scan arrives.
    pub blink: bool,
    pub reading_light: ReadingLight,
    /// The scanner while the plugin is closed; `None` leaves it as it is.
    when_closed: Option<Duty>,
    /// The ring stays on while the user pauses the scanner.
    pub ring_in_pause: bool,
    /// Idle time before the automatic sleep in 100 ms, 0 for no sleep.
    pub sleep_after: u16,
}

/// The settings in the order of the settings page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Ring,
    Effect,
    Color,
    Speed,
    Brightness,
    SuccessLight,
    Blink,
    ReadingLight,
    RingInPause,
    WhenClosed,
    AutoSleep,
}

const ITEMS: [Item; 11] = [
    Item::Ring,
    Item::Effect,
    Item::Color,
    Item::Speed,
    Item::Brightness,
    Item::SuccessLight,
    Item::Blink,
    Item::ReadingLight,
    Item::RingInPause,
    Item::WhenClosed,
    Item::AutoSleep,
];

impl Item {
    /// Key of the name in the i18n table.
    pub fn key(self) -> &'static str {
        match self {
            Item::Ring => "s_ring",
            Item::Effect => "s_effect",
            Item::Color => "s_color",
            Item::Speed => "s_speed",
            Item::Brightness => "s_brightness",
            Item::SuccessLight => "s_success",
            Item::Blink => "s_blink",
            Item::ReadingLight => "s_light",
            Item::RingInPause => "s_pause",
            Item::WhenClosed => "s_closed",
            Item::AutoSleep => "s_sleep",
        }
    }

    /// Keys of the values a list offers, empty for a setting without a list.
    pub fn choices(self) -> Vec<&'static str> {
        match self {
            Item::Effect => keys(&EFFECTS),
            Item::Color => keys(&COLORS),
            Item::ReadingLight => keys(&LIGHTS),
            Item::WhenClosed => keys(&CLOSED),
            Item::AutoSleep => keys(&SLEEPS),
            _ => Vec::new(),
        }
    }
}

fn index_of<T: PartialEq>(table: &[Choice<T>], value: &T) -> usize {
    table.iter().position(|(v, _)| v == value).unwrap_or(0)
}

/// The value at `index`; an unknown one reads as the first.
fn value_at<T: Copy>(table: &[Choice<T>], index: u32) -> T {
    table.get(index as usize).unwrap_or(&table[0]).0
}

fn keys<T>(table: &[Choice<T>]) -> Vec<&'static str> {
    table.iter().map(|(_, key)| *key).collect()
}

fn on_off(on: bool) -> &'static str {
    if on {
        "v_on"
    } else {
        "v_off"
    }
}

impl Settings {
    /// Lights close to the scanner's own defaults, and off while the plugin is
    /// closed.
    pub const DEFAULT: Self = Self {
        ring: true,
        effect: Effect::Rainbow,
        color: RED,
        speed: SPEED_PRESET,
        brightness: BRIGHTNESS_FULL,
        success_light: true,
        blink: true,
        reading_light: ReadingLight::WhileReading,
        when_closed: Some(Duty::Resting),
        ring_in_pause: false,
        sleep_after: 0,
    };

    /// Storage form: effect in bits 0-2, automatic sleep 3-5, reading light
    /// 6-7, colour 8-10, closed plugin 11-12, one bit each in 13-15 and 23,
    /// speed 16-22, brightness 24-31.
    pub fn to_u32(self) -> u32 {
        index_of(&EFFECTS, &self.effect) as u32
            | (index_of(&SLEEPS, &self.sleep_after) as u32) << 3
            | (index_of(&LIGHTS, &self.reading_light) as u32) << 6
            | (index_of(&COLORS, &self.color) as u32) << 8
            | (index_of(&CLOSED, &self.when_closed) as u32) << 11
            | u32::from(self.ring) << 13
            | u32::from(self.success_light) << 14
            | u32::from(self.blink) << 15
            | u32::from(self.speed) << 16
            | u32::from(self.ring_in_pause) << 23
            | u32::from(self.brightness) << 24
    }

    /// A value out of range reads as its preset.
    pub fn from_u32(raw: u32) -> Self {
        let within = |range: RangeInclusive<u8>, value: u32, preset: u8| {
            let value = value as u8;
            if range.contains(&value) {
                value
            } else {
                preset
            }
        };
        Self {
            effect: value_at(&EFFECTS, raw & 0x7),
            sleep_after: value_at(&SLEEPS, raw >> 3 & 0x7),
            reading_light: value_at(&LIGHTS, raw >> 6 & 0x3),
            color: value_at(&COLORS, raw >> 8 & 0x7),
            when_closed: value_at(&CLOSED, raw >> 11 & 0x3),
            ring: raw >> 13 & 1 != 0,
            success_light: raw >> 14 & 1 != 0,
            blink: raw >> 15 & 1 != 0,
            ring_in_pause: raw >> 23 & 1 != 0,
            speed: within(SPEEDS, raw >> 16 & 0x7F, SPEED_PRESET),
            brightness: within(BRIGHTNESSES, raw >> 24, BRIGHTNESS_FULL),
        }
    }

    /// The settings that apply, in the order of the settings page.
    pub fn items(&self) -> Vec<Item> {
        let animated = matches!(self.effect, Effect::Rainbow | Effect::Breathing);
        let lit = self.effect != Effect::Dark;
        ITEMS
            .into_iter()
            .filter(|item| match item {
                Item::Speed => animated,
                Item::Brightness => self.effect == Effect::Fixed,
                Item::Ring | Item::SuccessLight | Item::ReadingLight | Item::RingInPause => lit,
                _ => true,
            })
            .collect()
    }

    /// Flips an on/off setting; `false` for one with more values.
    pub fn toggle(&mut self, item: Item) -> bool {
        let value = match item {
            Item::Ring => &mut self.ring,
            Item::SuccessLight => &mut self.success_light,
            Item::Blink => &mut self.blink,
            Item::RingInPause => &mut self.ring_in_pause,
            _ => return false,
        };
        *value = !*value;
        true
    }

    /// Sets a setting to entry `index` of [`Item::choices`]. A colour also
    /// selects an effect that shows it.
    pub fn choose(&mut self, item: Item, index: u32) {
        match item {
            Item::Effect => self.effect = value_at(&EFFECTS, index),
            Item::ReadingLight => self.reading_light = value_at(&LIGHTS, index),
            Item::WhenClosed => self.when_closed = value_at(&CLOSED, index),
            Item::AutoSleep => self.sleep_after = value_at(&SLEEPS, index),
            Item::Color => {
                self.color = value_at(&COLORS, index);
                if self.effect != Effect::Breathing {
                    self.effect = Effect::Fixed;
                }
            }
            _ => {}
        }
    }

    /// Key of a setting's value in the i18n table, empty for a number.
    pub fn value_key(&self, item: Item) -> &'static str {
        match item {
            Item::Ring => on_off(self.ring),
            Item::Effect => EFFECTS[index_of(&EFFECTS, &self.effect)].1,
            Item::Color => COLORS[index_of(&COLORS, &self.color)].1,
            Item::Speed | Item::Brightness => "",
            Item::ReadingLight => LIGHTS[index_of(&LIGHTS, &self.reading_light)].1,
            Item::SuccessLight => on_off(self.success_light),
            Item::Blink => on_off(self.blink),
            Item::RingInPause => on_off(self.ring_in_pause),
            Item::WhenClosed => CLOSED[index_of(&CLOSED, &self.when_closed)].1,
            Item::AutoSleep => SLEEPS[index_of(&SLEEPS, &self.sleep_after)].1,
        }
    }

    /// The effect on the ring for a duty.
    fn shown(&self, duty: Duty) -> Option<Effect> {
        (matches!(duty, Duty::Scanning | Duty::Lit) && self.ring).then_some(self.effect)
    }

    fn lights_on_success(&self) -> bool {
        self.success_light && self.effect != Effect::Dark
    }

    /// The duty while the user pauses the scanner.
    pub fn paused_duty(&self) -> Duty {
        self.lit_or_resting(self.ring_in_pause)
    }

    /// The duty while the plugin is closed, `None` to leave the scanner as it
    /// is.
    pub fn closed_duty(&self) -> Option<Duty> {
        match self.when_closed {
            Some(Duty::Lit) => Some(self.lit_or_resting(true)),
            other => other,
        }
    }

    /// A ring that shows nothing is no reason to go on reading.
    fn lit_or_resting(&self, wanted: bool) -> Duty {
        if wanted && self.ring && self.effect != Effect::Dark {
            Duty::Lit
        } else {
            Duty::Resting
        }
    }

    /// The commands that put the scanner into a duty. The brightness goes
    /// before the ring, so a new colour starts with it. Scans that nobody uses
    /// go out without the length header, so that they do not match the
    /// `uart_trigger` of the manifest.
    pub fn commands(&self, duty: Duty) -> Vec<Op> {
        let bits = |register, bits, on| Op::Bits { register, bits, on };
        let framed = |on| bits(scanner::REG_OUTPUT, scanner::OUTPUT_FRAMED, on);
        let typed = scanner::OUTPUT_FRAMED | scanner::OUTPUT_TYPED;
        let mut ops = vec![Op::Write(
            scanner::REG_SLEEP,
            self.sleep_registers(duty).to_vec(),
        )];
        match duty {
            Duty::Scanning => {
                ops.push(bits(scanner::REG_ENCODING, scanner::ENCODING_UTF8, true));
                ops.push(Op::Write(
                    scanner::REG_PREFIX,
                    vec![scanner::PREFIX_ONE_BYTE, code::MARK],
                ));
                ops.push(bits(scanner::REG_OUTPUT, typed, true));
            }
            Duty::Lit => ops.push(framed(false)),
            Duty::Resting | Duty::Ready => {}
        }
        let level = vec![self.light_level(duty)];
        let ring = self.ring_registers(duty).to_vec();
        ops.push(Op::Write(scanner::REG_LIGHT_LEVEL, level));
        ops.push(Op::Write(scanner::REG_RING, ring));
        ops.push(Op::Write(scanner::REG_MODE, vec![self.mode(duty)]));
        if duty == Duty::Scanning {
            // Last, so that the scanner reads even if it does not take them.
            for (i, types) in scanner::ALL_TYPES.chunks(scanner::WRITE_MAX).enumerate() {
                let first = scanner::REG_TYPES + (i * scanner::WRITE_MAX) as u16;
                ops.push(Op::Write(first, types.to_vec()));
            }
        }
        ops
    }

    /// Values of the sleep registers for a duty. A sleeping scanner has no
    /// light, and it is not known whether it still reads.
    pub fn sleep_registers(&self, duty: Duty) -> [u8; 2] {
        let value = if self.sleep_after == 0 || matches!(duty, Duty::Ready | Duty::Lit) {
            NO_SLEEP
        } else {
            SLEEP_ON | self.sleep_after
        };
        value.to_be_bytes()
    }

    /// Value of the mode register for a duty.
    pub fn mode(&self, duty: Duty) -> u8 {
        if duty == Duty::Resting {
            return MODE_IDLE;
        }
        let light = match self.reading_light {
            _ if self.shown(duty) == Some(Effect::Fixed) => 2,
            _ if self.effect == Effect::Dark => 0,
            ReadingLight::Off => 0,
            ReadingLight::WhileReading => 1,
            ReadingLight::Always => 2,
        };
        let success = if self.lights_on_success() {
            MODE_SUCCESS_LIGHT
        } else {
            0
        };
        success | light << MODE_LIGHT_SHIFT | MODE_CONTINUOUS
    }

    /// Value of the brightness register for a duty.
    pub fn light_level(&self, duty: Duty) -> u8 {
        match self.shown(duty) {
            Some(Effect::Fixed) => self.brightness,
            _ => BRIGHTNESS_FULL,
        }
    }

    /// Values of the ring registers: the light on success shares the first one
    /// with lamp 1, lamps 2 to 7 follow in pairs, then the time per lamp. The
    /// ring is dark while the plugin is closed.
    pub fn ring_registers(&self, duty: Duty) -> [u8; 5] {
        let step = SPEED_SPAN * u16::from(self.speed) / u16::from(*SPEEDS.end());
        let time = (SLOWEST_TIME - step) as u8;
        let shown = self.shown(duty);
        let (lamps, time) = match shown {
            None | Some(Effect::Dark) => ([DARK; 7], DARK_TIME),
            Some(Effect::Hal) => ([RED; 7], HAL_TIME),
            Some(Effect::Rainbow) => ([RED, YELLOW, GREEN, CYAN, BLUE, MAGENTA, WHITE], time),
            Some(Effect::Breathing) => ([self.color; 7], time),
            Some(Effect::Fixed) => ([self.color; 7], FIXED_TIME),
        };
        let success = match shown {
            _ if !self.lights_on_success() => DARK,
            // White stands out from the red eye.
            Some(Effect::Hal) => WHITE,
            _ => GREEN,
        };
        let [l1, l2, l3, l4, l5, l6, l7] = lamps;
        [
            l1 << 4 | success,
            l2 << 4 | l3,
            l4 << 4 | l5,
            l6 << 4 | l7,
            time,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(effect: Effect) -> Settings {
        Settings {
            effect,
            ..Settings::DEFAULT
        }
    }

    #[test]
    fn ring_effects() {
        let open = |effect| with(effect).ring_registers(Duty::Scanning);
        assert_eq!(open(Effect::Hal), [0xCF, 0xCC, 0xCC, 0xCC, 30]);
        assert_eq!(open(Effect::Rainbow), [0xCA, 0xEA, 0xB9, 0xDF, 40]);
        let mut s = with(Effect::Breathing);
        s.color = BLUE;
        s.success_light = false;
        s.speed = *SPEEDS.start();
        assert_eq!(
            s.ring_registers(Duty::Scanning),
            [0x90, 0x99, 0x99, 0x99, 60]
        );
        s.speed = *SPEEDS.end();
        assert_eq!(s.ring_registers(Duty::Scanning)[4], 20);
        s.ring = false;
        assert_eq!(s.ring_registers(Duty::Scanning), [0, 0, 0, 0, 5]);
    }

    #[test]
    fn fixed_ring_uses_the_reading_light() {
        let mut s = with(Effect::Fixed);
        s.color = BLUE;
        s.brightness = 10;
        s.reading_light = ReadingLight::Off;
        assert_eq!(
            s.ring_registers(Duty::Scanning),
            [0x9A, 0x99, 0x99, 0x99, 0xFF]
        );
        assert_eq!(
            (s.mode(Duty::Scanning), s.light_level(Duty::Scanning)),
            (0x8A, 10)
        );
        assert!(s.items().contains(&Item::Brightness));
        // Any other state has the chosen reading light at full brightness.
        assert_eq!(
            (s.mode(Duty::Ready), s.light_level(Duty::Ready)),
            (0x82, 99)
        );
        s.ring = false;
        assert_eq!(
            (s.mode(Duty::Scanning), s.light_level(Duty::Scanning)),
            (0x82, 99)
        );
        s.ring = true;
        s.effect = Effect::Breathing;
        s.reading_light = ReadingLight::WhileReading;
        assert_eq!(
            (s.mode(Duty::Scanning), s.light_level(Duty::Scanning)),
            (0x86, 99)
        );
        assert!(!s.items().contains(&Item::Brightness));
    }

    #[test]
    fn light_off_still_scans() {
        let mut s = with(Effect::Dark);
        s.reading_light = ReadingLight::Always;
        for duty in [Duty::Scanning, Duty::Ready] {
            assert_eq!(s.ring_registers(duty), [0, 0, 0, 0, 5]);
            assert_eq!(s.mode(duty), 0x02);
        }
        s.ring = false;
        assert_eq!(s.mode(Duty::Scanning), 0x02);
        assert_eq!(
            s.items(),
            [
                Item::Effect,
                Item::Color,
                Item::Blink,
                Item::WhenClosed,
                Item::AutoSleep
            ]
        );
    }

    #[test]
    fn a_colour_selects_an_effect_that_shows_it() {
        let green = Item::Color.choices().iter().position(|k| *k == "v_green");
        for (before, after) in [
            (Effect::Hal, Effect::Fixed),
            (Effect::Dark, Effect::Fixed),
            (Effect::Breathing, Effect::Breathing),
        ] {
            let mut s = with(before);
            s.choose(Item::Color, green.unwrap() as u32);
            assert_eq!((s.effect, s.color), (after, GREEN));
        }
    }

    #[test]
    fn closed_scanner_rests_or_is_ready() {
        let mut s = Settings::DEFAULT;
        assert_eq!(s.closed_duty(), Some(Duty::Resting));
        assert_eq!(s.mode(Duty::Resting), 0x81);
        assert_eq!(s.mode(Duty::Ready), 0x86);
        for duty in [Duty::Resting, Duty::Ready] {
            assert_eq!(s.ring_registers(duty), [0x0A, 0, 0, 0, 5]);
        }
        s.choose(Item::WhenClosed, 2);
        assert_eq!(s.closed_duty(), None);
    }

    #[test]
    fn light_without_scans() {
        let mut s = with(Effect::Fixed);
        s.brightness = 10;
        assert_eq!(s.paused_duty(), Duty::Resting);
        s.toggle(Item::RingInPause);
        s.choose(Item::WhenClosed, 3);
        assert_eq!(s.value_key(Item::WhenClosed), "v_light_only");
        assert_eq!(s.paused_duty(), Duty::Lit);
        assert_eq!(s.closed_duty(), Some(Duty::Lit));
        assert_eq!((s.mode(Duty::Lit), s.light_level(Duty::Lit)), (0x8A, 10));
        for effect in [Effect::Rainbow, Effect::Hal, Effect::Breathing] {
            s.effect = effect;
            assert_eq!(s.mode(Duty::Lit), 0x86);
            assert_eq!(
                s.ring_registers(Duty::Lit),
                s.ring_registers(Duty::Scanning)
            );
        }
        s.effect = Effect::Dark;
        assert_eq!(s.paused_duty(), Duty::Resting);
        s.effect = Effect::Hal;
        s.ring = false;
        assert_eq!(s.closed_duty(), Some(Duty::Resting));
    }

    #[test]
    fn commands_for_a_duty() {
        let s = Settings::DEFAULT;
        let framed = |duty| {
            s.commands(duty).into_iter().find_map(|op| match op {
                Op::Bits { register, on, .. } if register == scanner::REG_OUTPUT => Some(on),
                _ => None,
            })
        };
        assert_eq!(framed(Duty::Scanning), Some(true));
        assert_eq!(framed(Duty::Lit), Some(false));
        assert_eq!(framed(Duty::Ready), None);
        assert_eq!(
            s.commands(Duty::Resting),
            [
                Op::Write(0x07, vec![0x01, 0x2C]),
                Op::Write(0x15, vec![99]),
                Op::Write(0x1B, vec![0x0A, 0, 0, 0, 5]),
                Op::Write(0x00, vec![0x81]),
            ]
        );
    }

    #[test]
    fn code_types_follow_the_mode_in_short_commands() {
        let ops = Settings::DEFAULT.commands(Duty::Scanning);
        let mode = ops
            .iter()
            .position(|op| matches!(op, Op::Write(scanner::REG_MODE, _)))
            .unwrap();
        let mut types: Vec<u8> = Vec::new();
        for op in &ops[mode + 1..] {
            let Op::Write(register, values) = op else {
                panic!("{:?}", op);
            };
            assert_eq!(usize::from(*register - scanner::REG_TYPES), types.len());
            types.extend(values);
        }
        assert_eq!(types, scanner::ALL_TYPES);
        for op in &ops {
            assert!(!matches!(op, Op::Write(_, v) if v.len() > scanner::WRITE_MAX));
        }
    }

    #[test]
    fn automatic_sleep() {
        let mut s = Settings::DEFAULT;
        assert_eq!(s.sleep_registers(Duty::Resting), [0x01, 0x2C]);
        s.choose(Item::AutoSleep, 1);
        assert_eq!(s.sleep_registers(Duty::Scanning), [0x80, 30]);
        assert_eq!(s.sleep_registers(Duty::Resting), [0x80, 30]);
        for awake in [Duty::Ready, Duty::Lit] {
            assert_eq!(s.sleep_registers(awake), [0x01, 0x2C]);
        }
        s.choose(Item::AutoSleep, 4);
        assert_eq!(s.sleep_registers(Duty::Resting), [0x8B, 0xB8]);
    }

    #[test]
    fn scanning_modes() {
        let mut s = Settings::DEFAULT;
        assert_eq!(s.mode(Duty::Scanning), 0x86);
        s.success_light = false;
        s.reading_light = ReadingLight::Always;
        assert_eq!(s.mode(Duty::Scanning), 0x0A);
        s.reading_light = ReadingLight::Off;
        assert_eq!(s.mode(Duty::Scanning), 0x02);
    }

    #[test]
    fn every_value_survives_storage() {
        let stored = |s: Settings| assert_eq!(Settings::from_u32(s.to_u32()), s);
        for item in ITEMS {
            let mut s = Settings::DEFAULT;
            for (index, key) in item.choices().into_iter().enumerate() {
                s.choose(item, index as u32);
                assert_eq!(s.value_key(item), key);
                stored(s);
            }
            s.toggle(item);
            stored(s);
        }
        stored(Settings {
            speed: *SPEEDS.end(),
            brightness: *BRIGHTNESSES.start(),
            ..Settings::DEFAULT
        });
        let unknown = Settings::from_u32(0xF);
        assert_eq!(unknown.effect, Effect::Rainbow);
        assert_eq!((unknown.speed, unknown.brightness), (50, 99));
    }
}
