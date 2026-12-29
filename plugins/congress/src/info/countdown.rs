//! \file
//! \brief Congress countdown phase.

use crate::core::civil::{days_from_civil, to_local, Zone, SECS_PER_HOUR};

/// \brief Position of `now` relative to the congress span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Before {
        secs: i64,
    },
    /// `day` is 1-based; `days` counts the local dates the span covers.
    During {
        day: u8,
        days: u8,
        secs_left: i64,
    },
    After,
}

fn local_day(utc: i64, offset_s: i32) -> i64 {
    let t = to_local(utc, offset_s);
    days_from_civil(t.year, t.month, t.day)
}

/// \brief Phase of `now` for the UTC `span` (start inclusive, end exclusive) in the time of the conference.
pub fn phase(now: i64, span: (i64, i64), zone: Zone) -> Phase {
    let (start, end) = span;
    if now < start {
        return Phase::Before { secs: start - now };
    }
    if now >= end {
        return Phase::After;
    }
    let first = local_day(start, zone.offset_s);
    let cutoff = i64::from(zone.cutoff_h) * SECS_PER_HOUR;
    let days =
        (local_day(end - 1 - cutoff, zone.offset_s) - first + 1).clamp(1, i64::from(u8::MAX));
    let day = (local_day(now - cutoff, zone.offset_s) - first + 1).clamp(1, days);
    Phase::During {
        day: day as u8,
        days: days as u8,
        secs_left: end - now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZONE: Zone = Zone {
        offset_s: 3600,
        cutoff_h: 6,
    };
    use crate::core::civil::local_to_utc;

    fn local(y: i32, m: u8, d: u8, hh: u8, mm: u8) -> i64 {
        local_to_utc(y, m, d, hh, mm, 3600)
    }

    #[test]
    fn phases() {
        let span = (local(2026, 12, 27, 11, 0), local(2026, 12, 30, 18, 0));
        assert!(matches!(
            phase(local(2026, 12, 28, 14, 0), span, ZONE),
            Phase::During {
                day: 2,
                days: 4,
                ..
            }
        ));
        assert!(matches!(
            phase(local(2026, 12, 20, 0, 0), span, ZONE),
            Phase::Before { .. }
        ));
        assert_eq!(phase(span.1, span, ZONE), Phase::After);
    }

    #[test]
    fn talks_after_midnight_add_no_day() {
        let span = (local(2026, 12, 28, 10, 30), local(2026, 12, 30, 1, 10));
        let ph = phase(local(2026, 12, 29, 14, 0), span, ZONE);
        assert!(
            matches!(
                ph,
                Phase::During {
                    day: 2,
                    days: 2,
                    ..
                }
            ),
            "{ph:?}"
        );
    }

    #[test]
    fn night_belongs_to_previous_day() {
        let span = (local(2026, 12, 27, 11, 0), local(2026, 12, 30, 18, 0));
        let night = phase(local(2026, 12, 28, 3, 0), span, ZONE);
        assert!(matches!(night, Phase::During { day: 1, .. }));
        let last = phase(local(2026, 12, 30, 17, 0), span, ZONE);
        assert_eq!(
            last,
            Phase::During {
                day: 4,
                days: 4,
                secs_left: 3600
            }
        );
    }
}
