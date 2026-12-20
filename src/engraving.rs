use crate::edit::ScorePosition;
use crate::layout::{
    ACCIDENTAL_OFFSET, Beam, CLEF_X, CLEF_Y, PlacedEvent, STAFF_BOTTOM, STAFF_START, STAFF_TOP,
    STEM_THICKNESS, StaffLayout, Stem, StemDirection,
};
use crate::score::{Accidental, Duration, Dynamic, EventId, EventKind};

pub const BEAM_HALF_THICKNESS: f32 = 0.25;
const GLYPH_EM_SPACES: f32 = 4.0;
const DYNAMIC_EM_SPACES: f32 = 2.8;

#[derive(Clone, Copy)]
pub enum Ink {
    Normal,
    Selected,
    Sounding,
}

pub trait StaffTarget {
    fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, ink: Ink);
    fn sized_glyph(&mut self, glyph: char, x: f32, baseline: f32, em_spaces: f32, ink: Ink);

    fn glyph(&mut self, glyph: char, x: f32, baseline: f32, ink: Ink) {
        self.sized_glyph(glyph, x, baseline, GLYPH_EM_SPACES, ink);
    }
    fn beam(&mut self, beam: Beam);

    fn event_ink(&self, _id: EventId, selected: bool) -> Ink {
        if selected { Ink::Selected } else { Ink::Normal }
    }

    fn stem(&mut self, stem: Stem, ink: Ink) {
        self.rect(
            stem.x,
            stem.attachment.min(stem.tip),
            STEM_THICKNESS,
            (stem.attachment - stem.tip).abs(),
            ink,
        );
    }
}

// Staff coordinates are measured in staff spaces. The targets apply their own
// scale and origin, while engraving decisions stay shared.
pub fn draw_staff(
    target: &mut impl StaffTarget,
    staff: &StaffLayout,
    selection: Option<EventId>,
    cursor: Option<ScorePosition>,
) {
    for line in 0..5 {
        horizontal_line(
            target,
            STAFF_START,
            STAFF_TOP + line as f32,
            staff.end - STAFF_START,
            0.13,
        );
    }
    for &x in &staff.barlines {
        target.rect(
            x - 0.08,
            STAFF_TOP,
            0.16,
            STAFF_BOTTOM - STAFF_TOP,
            Ink::Normal,
        );
    }
    if let Some(position) = cursor {
        target.rect(
            staff.slot_x(position) - 0.3,
            STAFF_TOP - 0.4,
            0.12,
            STAFF_BOTTOM - STAFF_TOP + 0.8,
            Ink::Selected,
        );
    }
    target.glyph('\u{E050}', CLEF_X, CLEF_Y, Ink::Normal);
    for event in &staff.events {
        let ink = target.event_ink(event.id, selection == Some(event.id));
        draw_event(target, event, ink);
    }
    for &beam in &staff.beams {
        target.beam(beam);
    }
    for &(x, dynamic) in &staff.dynamics {
        let glyph = match dynamic {
            Dynamic::Pianissimo => '\u{E52B}',
            Dynamic::Piano => '\u{E520}',
            Dynamic::MezzoPiano => '\u{E52C}',
            Dynamic::MezzoForte => '\u{E52D}',
            Dynamic::Forte => '\u{E522}',
            Dynamic::Fortissimo => '\u{E52F}',
        };
        target.sized_glyph(
            glyph,
            x,
            staff.dynamic_baseline,
            DYNAMIC_EM_SPACES,
            Ink::Normal,
        );
    }
}

fn horizontal_line(target: &mut impl StaffTarget, x: f32, y: f32, width: f32, thickness: f32) {
    target.rect(x, y - thickness / 2.0, width, thickness, Ink::Normal);
}

fn draw_event(target: &mut impl StaffTarget, event: &PlacedEvent, ink: Ink) {
    let PlacedEvent {
        x,
        y,
        duration,
        kind,
        ..
    } = *event;

    // These SMuFL glyphs are shared by the screen and PDF targets.
    if kind == EventKind::Rest {
        let glyph = match duration {
            Duration::Whole => '\u{E4E3}',
            Duration::Half => '\u{E4E4}',
            Duration::Quarter => '\u{E4E5}',
            Duration::Eighth => '\u{E4E6}',
        };
        target.glyph(glyph, x, y, ink);
        return;
    }

    let ledger_width = if duration == Duration::Whole {
        2.38
    } else {
        1.96
    };
    for line in event.ledger_lines() {
        horizontal_line(target, x - 0.33, line, ledger_width, 0.16);
    }

    if let Some(accidental) = event.accidental {
        let glyph = match accidental {
            Accidental::Flat => '\u{E260}',
            Accidental::Natural => '\u{E261}',
            Accidental::Sharp => '\u{E262}',
        };
        target.glyph(glyph, x - ACCIDENTAL_OFFSET, y, ink);
    }

    if let Some(stem) = event.stem() {
        target.stem(stem, ink);
        if stem.flagged {
            let glyph = match stem.direction {
                StemDirection::Up => '\u{E240}',
                StemDirection::Down => '\u{E241}',
            };
            target.glyph(glyph, stem.x, stem.tip, ink);
        }
    }
    let glyph = match duration {
        Duration::Eighth | Duration::Quarter => '\u{E0A4}',
        Duration::Half => '\u{E0A3}',
        Duration::Whole => '\u{E0A2}',
    };
    target.glyph(glyph, x, y, ink);
}
