//! \file
//! \brief Search results: the events found as a list with day, time and room.

use super::day::{event_list, position};
use super::layout::*;
use super::{day_time, room_of, Cx, Graphics, ResultsState};
use crate::gfx::paint::Painter;
use crate::gfx::text::{truncate, Font};
use crate::gfx::widgets::footer;
use crate::i18n::fill;

/// \brief Date, time and whole room name of the selected event, the list and the key footer.
pub(super) fn render(st: &ResultsState, cx: &Cx, p: &mut dyn Painter) -> Graphics {
    let event = st.list.get(st.sel).copied();
    if let Some((s, e)) = cx
        .data
        .schedule()
        .and_then(|s| Some((s, s.events.get(event?)?)))
    {
        let when = day_time(cx, e.start);
        let line = match room_of(s, e) {
            "" => when,
            room => fill(&cx.tr.tr("title_ctx"), &[("name", &when), ("ctx", room)]),
        };
        let line = truncate(&line, TEXT_W, Font::Small);
        p.text(MARGIN_X, RESULTS_INFO_Y, &line, Font::Small, false);
    }
    event_list(p, cx, &st.list, st.sel, true);
    let position = position(cx, st.sel, st.list.len());
    footer(p, &cx.tr.tr("hint_results"), position.as_deref());
    Graphics {
        event,
        timeline: None,
    }
}
