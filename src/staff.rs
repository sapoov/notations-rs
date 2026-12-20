use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::text::{self, Renderer as _};
use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Shell, Widget};
use iced::{
    Color, Element, Event, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, alignment,
    mouse,
};
use notations::playback::{PlaybackPosition, SoundingNotes};

use crate::Message;
use crate::edit::{InsertEvent, ScorePosition};
use crate::engraving::{BEAM_HALF_THICKNESS, Ink, StaffTarget, draw_staff};
use crate::fonts;
use crate::layout::{Beam, STAFF_BOTTOM, STAFF_TOP, STEM_THICKNESS, StaffLayout, Stem};
use crate::score::{Accidental, Duration, EventId, EventKind};
use crate::ui::theme::PaperStyle;

const STAFF_SPACE_PIXELS: f32 = 12.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Zoom {
    #[default]
    Normal,
    Double,
}

impl Zoom {
    pub const fn scale(self) -> f32 {
        match self {
            Self::Normal => 1.0,
            Self::Double => 2.0,
        }
    }

    pub fn staff_space(self) -> f32 {
        STAFF_SPACE_PIXELS * self.scale()
    }

    fn staff_point(self, pointer: Point) -> Point {
        let space = self.staff_space();
        Point::new(pointer.x / space, pointer.y / space)
    }
}

pub struct Staff<'a> {
    pub layout: &'a StaffLayout,
    pub selection: Option<EventId>,
    pub zoom: Zoom,
    pub entering: bool,
    pub entry_cursor: Option<ScorePosition>,
    pub playhead: Option<PlaybackPosition>,
    pub sounding: SoundingNotes<'a>,
    pub duration: Duration,
    pub accidental: Accidental,
    pub(crate) colors: PaperStyle,
}

impl Staff<'_> {
    fn click_message(&self, pointer: Point) -> Option<Message> {
        staff_click(
            self.layout,
            self.zoom.staff_point(pointer),
            0,
            self.entering.then_some((self.duration, self.accidental)),
        )
    }
}

pub(crate) fn staff_click(
    staff: &StaffLayout,
    Point { x, y }: Point,
    first_measure: usize,
    entry: Option<(Duration, Accidental)>,
) -> Option<Message> {
    if let Some((duration, accidental)) = entry {
        let (mut position, pitch) = staff.entry_at(x, y)?;
        position.measure += first_measure;
        Some(Message::InsertEvent(InsertEvent {
            position,
            kind: EventKind::Note(pitch.with_accidental(accidental)),
            duration,
        }))
    } else {
        Some(Message::SelectEvent(staff.hit_test(x, y)))
    }
}

impl Widget<Message, Theme, Renderer> for Staff<'_> {
    fn size(&self) -> Size<Length> {
        let space = self.zoom.staff_space();
        Size::new(
            Length::Fixed(self.layout.width() * space),
            Length::Fixed(self.layout.height() * space),
        )
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let size = self.size();
        layout::atomic(limits, size.width, size.height)
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };

        renderer.with_layer(clip, |renderer| {
            let mut colors = self.colors;
            if theme.extended_palette().is_dark {
                colors.ink = theme.extended_palette().background.base.text;
                colors.selection = theme.extended_palette().primary.base.color;
                colors.sounding = Color::from_rgb8(0xF6, 0x91, 0x67);
            }
            paint_staff(
                renderer,
                self.layout,
                bounds.position(),
                self.zoom.staff_space(),
                clip,
                StaffPaint {
                    colors,
                    selection: self.selection,
                    cursor: self.entry_cursor.filter(|_| self.entering),
                    playhead: self.playhead,
                    sounding: self.sounding,
                },
            );
        });
    }

    fn update(
        &mut self,
        _: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
        ) && cursor.is_over(*viewport)
            && let Some(pointer) = cursor.position_in(layout.bounds())
            && let Some(message) = self.click_message(pointer)
        {
            shell.publish(message);
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        _: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(*viewport)
            && let Some(pointer) = cursor.position_in(layout.bounds())
        {
            return match self.click_message(pointer) {
                Some(Message::InsertEvent(_)) => mouse::Interaction::Crosshair,
                Some(Message::SelectEvent(Some(_))) => mouse::Interaction::Pointer,
                _ => mouse::Interaction::default(),
            };
        }
        mouse::Interaction::default()
    }
}

impl<'a> From<Staff<'a>> for Element<'a, Message> {
    fn from(staff: Staff<'a>) -> Self {
        Element::new(staff)
    }
}

pub(crate) struct StaffPaint<'a> {
    pub(crate) colors: PaperStyle,
    pub selection: Option<EventId>,
    pub cursor: Option<ScorePosition>,
    pub playhead: Option<PlaybackPosition>,
    pub sounding: SoundingNotes<'a>,
}

pub(crate) fn paint_staff(
    renderer: &mut Renderer,
    staff: &StaffLayout,
    origin: Point,
    space: f32,
    clip: Rectangle,
    paint: StaffPaint<'_>,
) {
    if let Some(x) = paint
        .playhead
        .and_then(|position| staff.playhead_x(position))
    {
        let width = (0.16 * space).max(1.0);
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle::new(
                    Point::new(
                        origin.x + x * space - width / 2.0,
                        origin.y + (STAFF_TOP - 0.75) * space,
                    ),
                    Size::new(width, (STAFF_BOTTOM - STAFF_TOP + 1.5) * space),
                ),
                snap: false,
                ..renderer::Quad::default()
            },
            paint.colors.playhead,
        );
    }
    let mut painter = StaffPainter {
        renderer,
        origin,
        space,
        clip,
        colors: paint.colors,
        sounding: paint.sounding,
    };
    draw_staff(&mut painter, staff, paint.selection, paint.cursor);
}

struct StaffPainter<'a> {
    renderer: &'a mut Renderer,
    origin: Point,
    space: f32,
    clip: Rectangle,
    colors: PaperStyle,
    sounding: SoundingNotes<'a>,
}

impl StaffPainter<'_> {
    fn ink_color(&self, ink: Ink) -> Color {
        match ink {
            Ink::Normal => self.colors.ink,
            Ink::Selected => self.colors.selection,
            Ink::Sounding => self.colors.sounding,
        }
    }
}

impl StaffTarget for StaffPainter<'_> {
    fn event_ink(&self, id: EventId, selected: bool) -> Ink {
        if self.sounding.contains(id) {
            Ink::Sounding
        } else if selected {
            Ink::Selected
        } else {
            Ink::Normal
        }
    }

    fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, ink: Ink) {
        let size = Size::new(width * self.space, height * self.space);
        // Snapping both edges can erase strokes narrower than one logical pixel.
        let visible = Size::new(size.width.max(1.0), size.height.max(1.0));
        self.renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: self.origin.x + x * self.space + (size.width - visible.width) / 2.0,
                    y: self.origin.y + y * self.space + (size.height - visible.height) / 2.0,
                    width: visible.width,
                    height: visible.height,
                },
                snap: true,
                ..renderer::Quad::default()
            },
            self.ink_color(ink),
        );
    }

    fn stem(&mut self, stem: Stem, ink: Ink) {
        // Round the width once so stems at different horizontal positions
        // keep the same weight when their nominal edges fall between pixels.
        let nominal_width = STEM_THICKNESS * self.space;
        let width = nominal_width.ceil();
        let center = self.origin.x + stem.x * self.space + nominal_width / 2.0;
        self.renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: (center - width / 2.0).round(),
                    y: self.origin.y + stem.attachment.min(stem.tip) * self.space,
                    width,
                    height: (stem.attachment - stem.tip).abs() * self.space,
                },
                snap: false,
                ..renderer::Quad::default()
            },
            self.ink_color(ink),
        );
    }

    fn beam(&mut self, beam: Beam) {
        let origin_x = self.origin.x + beam.x * self.space;
        let start = origin_x.max(self.clip.x);
        let end = (origin_x + beam.width * self.space).min(self.clip.x + self.clip.width);
        if start >= end {
            return;
        }

        if beam.left_y == beam.right_y {
            self.rect(
                beam.x,
                beam.left_y - BEAM_HALF_THICKNESS,
                beam.width,
                2.0 * BEAM_HALF_THICKNESS,
                Ink::Normal,
            );
            return;
        }

        // Both Iced backends can draw quads. Sample the sloped edge at the
        // center of each logical pixel column so the stems meet the beam.
        for column in start.floor() as i32..end.ceil() as i32 {
            let left = start.max(column as f32);
            let right = end.min(column as f32 + 1.0);
            let middle = (left.midpoint(right) - self.origin.x) / self.space;
            self.renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: left,
                        y: self.origin.y + (beam.y_at(middle) - BEAM_HALF_THICKNESS) * self.space,
                        width: right - left,
                        height: 2.0 * BEAM_HALF_THICKNESS * self.space,
                    },
                    snap: false,
                    ..renderer::Quad::default()
                },
                self.colors.ink,
            );
        }
    }

    fn sized_glyph(&mut self, glyph: char, x: f32, baseline: f32, em_spaces: f32, ink: Ink) {
        let size = self.space * em_spaces;
        // Leland's ascent and descent have equal magnitude. A centered line
        // box puts the glyph baseline at its midpoint.
        let line_height = size * 5.0;
        self.renderer.fill_text(
            text::Text {
                content: glyph.to_string(),
                bounds: Size::new(size, line_height),
                size: Pixels(size),
                line_height: text::LineHeight::Absolute(Pixels(line_height)),
                font: fonts::LELAND,
                align_x: text::Alignment::Left,
                align_y: alignment::Vertical::Top,
                shaping: text::Shaping::Advanced,
                wrapping: text::Wrapping::None,
            },
            Point::new(
                self.origin.x + x * self.space,
                self.origin.y + baseline * self.space - line_height / 2.0,
            ),
            self.ink_color(ink),
            self.clip,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{ACCIDENTAL_OFFSET, STAFF_BOTTOM, STAFF_TOP, slot_x};
    use crate::score::{Measure, Pitch, Score};
    use iced::Font;
    use iced::advanced::{graphics, renderer::Headless};

    #[test]
    fn hit_testing_respects_both_zoom_levels_and_empty_space() {
        let layout = StaffLayout::new(&Score::example());
        let mut scale = STAFF_SPACE_PIXELS;

        for zoom in [Zoom::Normal, Zoom::Double] {
            let staff = Staff {
                layout: &layout,
                selection: None,
                zoom,
                entering: false,
                entry_cursor: None,
                playhead: None,
                sounding: SoundingNotes::default(),
                duration: Duration::Quarter,
                accidental: Accidental::Natural,
                colors: PaperStyle::default(),
            };
            for note in &layout.events {
                let center = Point::new((note.x + 0.65) * scale, note.y * scale);
                assert!(matches!(
                    staff.click_message(center),
                    Some(Message::SelectEvent(Some(id))) if id == note.id
                ));
            }

            let blank = Point::new((layout.end - 0.3) * scale, STAFF_TOP * scale);
            assert!(matches!(
                staff.click_message(blank),
                Some(Message::SelectEvent(None))
            ));
            scale *= 2.0;
        }
    }

    #[test]
    fn entry_click_emits_the_same_edit_at_each_zoom_level() {
        let mut score = Score::example();
        score.tracks[0].measures.push(Measure::default());
        let layout = StaffLayout::new(&score);
        let position = ScorePosition {
            measure: 2,
            slot: 1,
        };
        let expected = InsertEvent {
            position,
            kind: EventKind::Note(Pitch::E4.with_accidental(Accidental::Flat)),
            duration: Duration::Half,
        };

        for (zoom, scale) in [(Zoom::Normal, 12.0), (Zoom::Double, 24.0)] {
            let staff = Staff {
                layout: &layout,
                selection: None,
                zoom,
                entering: true,
                entry_cursor: Some(position),
                playhead: None,
                sounding: SoundingNotes::default(),
                duration: Duration::Half,
                accidental: Accidental::Flat,
                colors: PaperStyle::default(),
            };
            let pointer = Point::new((slot_x(position) + 0.65) * scale, STAFF_BOTTOM * scale);
            assert!(matches!(
                staff.click_message(pointer),
                Some(Message::InsertEvent(edit)) if edit == expected
            ));
        }
    }

    fn render_staff(layout: &StaffLayout, zoom: Zoom) -> impl Fn(f32, f32) -> u8 + use<> {
        render_staff_with_playhead(layout, zoom, None)
    }

    fn render_staff_with_playhead(
        layout: &StaffLayout,
        zoom: Zoom,
        playhead: Option<PlaybackPosition>,
    ) -> impl Fn(f32, f32) -> u8 + use<> {
        let render = render_staff_with_visuals(layout, zoom, playhead, SoundingNotes::default());
        move |x, y| render(x, y)[0]
    }

    fn render_staff_with_visuals(
        layout: &StaffLayout,
        zoom: Zoom,
        playhead: Option<PlaybackPosition>,
        sounding: SoundingNotes<'_>,
    ) -> impl Fn(f32, f32) -> [u8; 3] + use<> {
        graphics::text::font_system()
            .write()
            .unwrap()
            .load_font(fonts::LELAND_MUSIC.into());
        let staff = Staff {
            layout,
            selection: None,
            zoom,
            entering: false,
            entry_cursor: None,
            playhead,
            sounding,
            duration: Duration::Quarter,
            accidental: Accidental::Natural,
            colors: PaperStyle::default(),
        };
        let mut renderer = iced::futures::executor::block_on(<Renderer as Headless>::new(
            Font::DEFAULT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");

        let space = zoom.staff_space();
        let logical = Size::new(layout.width() * space, layout.height() * space);
        let node = layout::Node::new(logical);
        staff.draw(
            &Tree::empty(),
            &mut renderer,
            &Theme::Light,
            &renderer::Style::default(),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &Rectangle::with_size(logical),
        );

        let physical = Size::new((logical.width * 2.0) as u32, (logical.height * 2.0) as u32);
        let rgba = renderer.screenshot(physical, 2.0, PaperStyle::default().background);
        move |x, y| {
            let column = (x * space * 2.0) as usize;
            let row = (y * space * 2.0) as usize;
            let index = (row * physical.width as usize + column) * 4;
            rgba[index..index + 3].try_into().unwrap()
        }
    }

    #[test]
    fn continuous_staff_colors_the_sounding_note_only() {
        use crate::editor_playback::{EditorPlayback, OutputMode};
        use iced::time::Instant;

        let score = Score::example();
        let layout = StaffLayout::new(&score);
        let mut playback = EditorPlayback::new(&score, OutputMode::Silent).unwrap();
        playback.start(&score, None).unwrap();
        let now = Instant::now();
        let visuals = playback.visuals(now).unwrap();
        let render = render_staff_with_visuals(&layout, Zoom::Double, None, visuals.sounding);

        let head = |event: &crate::layout::PlacedEvent| render(event.x + 0.5, event.y);
        let [red, green, _] = head(&layout.events[0]);
        assert!(red.saturating_sub(green) > 100);
        let [red, _, _] = head(&layout.events[1]);
        assert!(red < 80);
    }

    #[test]
    fn continuous_staff_draws_the_playhead_at_an_interpolated_slot() {
        let layout = StaffLayout::new(&Score::example());
        let position = PlaybackPosition {
            measure: 1,
            slot: 3.5,
        };
        let at = |slot| layout.slot_x(ScorePosition { measure: 1, slot });
        let expected = at(3).midpoint(at(4));
        let without = render_staff(&layout, Zoom::Normal);
        let with = render_staff_with_playhead(&layout, Zoom::Normal, Some(position));
        assert_eq!(without(expected, STAFF_TOP - 0.5), 255);
        assert!(with(expected, STAFF_TOP - 0.5) < 245);
        assert_eq!(
            with(at(3), STAFF_TOP - 0.5),
            without(at(3), STAFF_TOP - 0.5)
        );
    }

    #[test]
    fn staff_line_remains_visible_inside_the_half_note() {
        let layout = StaffLayout::new(&Score::example());
        let half_note = &layout.events[4];

        for zoom in [Zoom::Normal, Zoom::Double] {
            let sample = render_staff(&layout, zoom);
            let x = half_note.x + 0.65;
            assert!(
                sample(x, half_note.y) < 100,
                "staff line in the opening at {zoom:?}"
            );
            assert!(
                sample(x, half_note.y - 0.17) > 200,
                "open counter at {zoom:?}"
            );
        }
    }

    #[test]
    fn third_measure_stems_match_the_weight_of_the_opening_measures() {
        let mut score = Score::example();
        score.tracks[0].measures.push(Measure::default());
        for (slot, pitch) in [
            Pitch::from_key("A").unwrap(),
            Pitch::from_written(b'C', 5, Accidental::Natural).unwrap(),
        ]
        .into_iter()
        .enumerate()
        {
            InsertEvent {
                position: ScorePosition {
                    measure: 2,
                    slot: slot as u8,
                },
                kind: EventKind::Note(pitch),
                duration: Duration::Eighth,
            }
            .apply(&mut score)
            .unwrap();
        }

        let staff = StaffLayout::new(&score);
        for zoom in [Zoom::Normal, Zoom::Double] {
            let sample = render_staff(&staff, zoom);
            let pixels_per_space = zoom.staff_space() * 2.0;
            let expected_width = (STEM_THICKNESS * zoom.staff_space()).ceil() as usize * 2;
            for index in [0, 4, 6, 7] {
                let stem = staff.events[index].stem().unwrap();
                let y = stem.attachment.min(stem.tip) + 1.25;
                let x = (stem.x * pixels_per_space) as usize;
                let dark = (x - 3..=x + 7)
                    .filter(|&col| sample((col as f32 + 0.5) / pixels_per_space, y) < 100)
                    .count();
                assert_eq!(dark, expected_width, "note {index} at {zoom:?}");
            }
        }
    }

    #[test]
    fn eighth_flag_and_half_rest_render_between_staff_lines() {
        let mut score = Score::example();
        score.tracks[0].measures.push(Measure::default());
        InsertEvent {
            position: ScorePosition {
                measure: 2,
                slot: 0,
            },
            kind: EventKind::Note(Pitch::from_key("C").unwrap()),
            duration: Duration::Eighth,
        }
        .apply(&mut score)
        .unwrap();
        let rest = InsertEvent {
            position: ScorePosition {
                measure: 2,
                slot: 2,
            },
            kind: EventKind::Rest,
            duration: Duration::Half,
        }
        .apply(&mut score)
        .unwrap()
        .event;

        let layout = StaffLayout::new(&score);
        let sample = render_staff(&layout, Zoom::Normal);
        let eighth = &layout.events[6];
        let half_rest = layout
            .events
            .iter()
            .find(|event| event.id == rest.id)
            .unwrap();

        // Sample to the right of the stem, between the two bottom staff lines.
        let flag_has_ink = (14..23).any(|dx| {
            (13..18)
                .any(|dy| sample(eighth.x + dx as f32 / 10.0, eighth.y - dy as f32 / 10.0) < 100)
        });
        assert!(flag_has_ink, "eighth-note flag");
        let (x, y) = (half_rest.x + 0.65, half_rest.y - 0.25);
        assert!(sample(x, y) < 100, "half-rest body");
        assert_eq!(layout.hit_test(x, y), Some(rest.id));
    }

    #[test]
    fn sharp_renders_to_the_left_of_its_notehead() {
        let mut score = Score::example();
        let pitch = Pitch::from_key("C")
            .unwrap()
            .with_accidental(Accidental::Sharp);
        let edit = InsertEvent {
            position: ScorePosition {
                measure: 0,
                slot: 0,
            },
            kind: EventKind::Note(pitch),
            duration: Duration::Quarter,
        }
        .apply(&mut score)
        .unwrap();
        let layout = StaffLayout::new(&score);
        let sample = render_staff(&layout, Zoom::Normal);
        let note = &layout.events[0];
        let sign_x = note.x - ACCIDENTAL_OFFSET;
        let has_ink = (0..10).any(|dx| {
            (2..12).any(|dy| sample(sign_x + dx as f32 / 10.0, note.y + dy as f32 / 10.0) < 100)
        });
        assert!(has_ink, "sharp to the left of a note below the staff");
        assert_eq!(layout.hit_test(sign_x + 0.4, note.y), Some(edit.event.id));
    }

    #[test]
    fn eighth_note_beam_renders_between_the_stems_and_is_rebuilt_after_undo() {
        use crate::App;

        let mut app = App::default();
        app.update(Message::SetEntry(true));
        app.update(Message::SetDuration(Duration::Eighth));
        for pitch in [Pitch::from_key("C").unwrap(), Pitch::from_key("D").unwrap()] {
            app.update(Message::EnterAtCursor(EventKind::Note(pitch)));
        }
        let [beam] = app.layout.beams.as_slice() else {
            panic!("expected one beam");
        };
        let x = beam.x + beam.width / 2.0;
        let y = beam.y_at(x) + 0.12;
        assert!(
            beam.right_y < beam.left_y,
            "rising notes tilt the beam upwards"
        );
        let sample = render_staff(&app.layout, Zoom::Normal);
        assert!(sample(x, y) < 100, "beam spans the gap between the stems");
        app.update(Message::Undo);
        assert!(app.layout.beams.is_empty());
        assert!(app.layout.events.last().unwrap().stem().unwrap().flagged);
        let sample = render_staff(&app.layout, Zoom::Normal);
        assert!(sample(x, y) > 150, "undo clears the beam between the notes");
        app.update(Message::Redo);
        assert_eq!(app.layout.beams.len(), 1);
    }

    #[test]
    fn eight_bar_entry_trial_with_keyboard_and_mixed_input() {
        use crate::score::SLOTS_PER_MEASURE;
        use crate::{App, key_message};
        use iced::keyboard::key::{Code, Named, Physical};
        use iced::keyboard::{self, Key};

        fn press(app: &mut App, key: Key) {
            let message = key_message(keyboard::Event::KeyPressed {
                modified_key: key.clone(),
                key,
                physical_key: Physical::Code(Code::KeyA),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            })
            .expect("mapped trial key");
            app.update(message);
            assert_eq!(app.entry_error, None);
        }

        fn character(app: &mut App, letter: char) {
            press(app, Key::Character(letter.to_string().into()));
        }

        for mixed_input in [false, true] {
            let started = std::time::Instant::now();
            let mut app = App::default();
            for _ in 0..7 {
                character(&mut app, 'm');
            }
            app.update(Message::SetEntry(true));
            let bars = [
                "3c4de2g",
                "=3c<<f4f0f2r",
                "-3b4br02a",
                "1r",
                "2e3gr",
                "4cdefgabc",
                "3farg",
                "2g3ec<<d",
            ];

            for (measure, keys) in bars.into_iter().enumerate() {
                assert_eq!(
                    app.focus.cursor,
                    Some(ScorePosition {
                        measure: measure + 2,
                        slot: 0
                    })
                );
                for key in keys.chars() {
                    if key == '<' {
                        press(&mut app, Key::Named(Named::ArrowLeft));
                    } else if mixed_input
                        && measure % 2 == 0
                        && let Some(pitch) = Pitch::from_key(&key.to_string())
                    {
                        let staff = Staff {
                            layout: &app.layout,
                            selection: app.focus.selection,
                            zoom: app.zoom,
                            entering: app.entering,
                            entry_cursor: app.focus.cursor,
                            playhead: None,
                            sounding: SoundingNotes::default(),
                            duration: app.duration,
                            accidental: app.accidental,
                            colors: app.theme.paper,
                        };
                        let slot = app.focus.cursor.unwrap();
                        let scale = staff.zoom.staff_space();
                        let y = STAFF_BOTTOM - f32::from(pitch.steps_above(Pitch::E4)) / 2.0;
                        let pointer = Point::new((slot_x(slot) + 0.65) * scale, y * scale);
                        let message = staff
                            .click_message(pointer)
                            .expect("editable staff position");
                        app.update(message);
                        assert_eq!(app.entry_error, None);
                    } else {
                        character(&mut app, key);
                    }
                }
                let events = &app.score.tracks[0].measures[measure + 2].events;
                let mut end = 0;
                for event in events {
                    assert_eq!(event.start_slot, end);
                    end += event.duration.slots();
                }
                assert_eq!(end, SLOTS_PER_MEASURE);
            }

            let f = Pitch::from_key("F").unwrap();
            let corrected_sharp = app.score.tracks[0].measures[3].events[0].kind;
            assert_eq!(
                corrected_sharp,
                EventKind::Note(f.with_accidental(Accidental::Sharp))
            );
            assert_eq!(
                app.score.tracks[0].measures[3].events[2].kind,
                EventKind::Note(f)
            );
            assert_eq!(
                app.score.tracks[0].measures[5].events[0].kind,
                EventKind::Rest
            );
            let corrected_final = EventKind::Note(Pitch::from_key("D").unwrap());
            assert_eq!(
                app.score.tracks[0].measures[9].events[2].kind,
                corrected_final
            );
            assert!(app.focus.cursor.is_none());
            app.update(Message::Undo);
            assert_eq!(
                app.score.tracks[0].measures[9].events[2].kind,
                EventKind::Note(Pitch::from_key("C").unwrap())
            );
            app.update(Message::Redo);
            assert_eq!(
                app.score.tracks[0].measures[9].events[2].kind,
                corrected_final
            );
            eprintln!(
                "Eight-bar {} replay completed in {:?}",
                if mixed_input {
                    "mixed-input"
                } else {
                    "keyboard"
                },
                started.elapsed()
            );
        }
    }
}
