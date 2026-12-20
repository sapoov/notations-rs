use notations::playback::{PlaybackPosition, SoundingNotes};
use std::borrow::Cow;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::text::{self, Renderer as _};
use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Shell, Widget};
use iced::{
    Color, Element, Event, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, alignment,
    mouse,
};

use crate::Message;
use crate::edit::ScorePosition;
use crate::fonts;
use crate::layout::{STAFF_TOP, StaffLayout};
use crate::score::{Accidental, Duration, EventId, Score};
use crate::staff::{StaffPaint, paint_staff, staff_click};
use crate::ui::theme::PaperStyle;

// Page dimensions and layout coordinates use typographic points.
pub(crate) const PAGE_MARGIN: f32 = 40.0;
pub(crate) const STAFF_SPACE: f32 = 6.0;
const TITLE_BAND: f32 = 42.0;
const FOOTER_BAND: f32 = 15.0;
const SYSTEM_GAP: f32 = 22.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Paper {
    #[default]
    Letter,
    A4,
}

impl Paper {
    pub const fn size(self) -> Size {
        match self {
            Self::Letter => Size::new(8.5 * 72.0, 11.0 * 72.0),
            Self::A4 => Size::new(210.0 * 72.0 / 25.4, 297.0 * 72.0 / 25.4),
        }
    }
}

pub struct PageSystem {
    pub first_measure: usize,
    pub x: f32,
    pub y: f32,
    pub staff: StaffLayout,
}

impl PageSystem {
    fn local_measure(&self, measure: usize) -> Option<usize> {
        let measure = measure.checked_sub(self.first_measure)?;
        (measure < self.staff.barlines.len()).then_some(measure)
    }

    fn local_position(&self, position: ScorePosition) -> Option<ScorePosition> {
        Some(ScorePosition {
            measure: self.local_measure(position.measure)?,
            ..position
        })
    }

    fn local_playhead(&self, position: PlaybackPosition) -> Option<PlaybackPosition> {
        Some(PlaybackPosition {
            measure: self.local_measure(position.measure)?,
            ..position
        })
    }

    fn bounds(&self) -> Rectangle {
        Rectangle {
            x: self.x,
            y: self.y,
            width: self.staff.width() * STAFF_SPACE,
            height: self.staff.height() * STAFF_SPACE,
        }
    }
}

pub struct ScorePage {
    pub number: usize,
    pub title_y: Option<f32>,
    pub footer_y: f32,
    pub systems: Vec<PageSystem>,
}

impl ScorePage {
    fn new(number: usize, height: f32) -> Self {
        Self {
            number,
            title_y: (number == 1).then_some(PAGE_MARGIN),
            footer_y: height - PAGE_MARGIN - FOOTER_BAND,
            systems: Vec::new(),
        }
    }

    pub(crate) fn labels<'a>(&self, title: &'a str, page_width: f32) -> Vec<PageLabel<'a>> {
        let mut labels = Vec::new();
        let center = page_width / 2.0;
        if let Some(y) = self.title_y {
            labels.push(PageLabel {
                content: title.into(),
                position: Point::new(center, y),
                size: 24.0,
                centered: true,
            });
        }
        for system in &self.systems {
            if system.first_measure > 0 {
                labels.push(PageLabel {
                    content: (system.first_measure + 1).to_string().into(),
                    position: Point::new(system.x, system.y),
                    size: 9.0,
                    centered: false,
                });
            }
        }
        labels.push(PageLabel {
            content: self.number.to_string().into(),
            position: Point::new(center, self.footer_y),
            size: 10.0,
            centered: true,
        });
        labels
    }
}

pub(crate) struct PageLabel<'a> {
    pub content: Cow<'a, str>,
    pub position: Point,
    pub size: f32,
    pub centered: bool,
}

pub struct PageLayout {
    pub paper: Paper,
    pub pages: Vec<ScorePage>,
}

impl PageLayout {
    #[cfg(test)]
    pub fn new(score: &Score, paper: Paper) -> Self {
        Self::for_track(score, paper, 0)
    }

    pub fn for_track(score: &Score, paper: Paper, track: usize) -> Self {
        let size = paper.size();
        let available = (size.width - 2.0 * PAGE_MARGIN) / STAFF_SPACE;
        let measures_per_system = StaffLayout::system_capacity(available);
        let mut pages = Vec::new();
        let mut page = ScorePage::new(1, size.height);
        let mut y = PAGE_MARGIN + TITLE_BAND;

        for (index, measures) in score.tracks[track]
            .measures
            .chunks(measures_per_system)
            .enumerate()
        {
            let justify = measures.len() == measures_per_system;
            let staff = StaffLayout::system(measures, available, justify);
            let height = staff.height() * STAFF_SPACE;
            if y + height > page.footer_y && !page.systems.is_empty() {
                pages.push(page);
                page = ScorePage::new(pages.len() + 1, size.height);
                y = PAGE_MARGIN;
            }
            page.systems.push(PageSystem {
                first_measure: index * measures_per_system,
                x: PAGE_MARGIN,
                y,
                staff,
            });
            y += height + SYSTEM_GAP;
        }
        pages.push(page);
        Self { paper, pages }
    }

    pub fn cursor_point(&self, position: ScorePosition, scale: f32, gap: f32) -> Option<Point> {
        self.staff_point(scale, gap, |system| {
            Some(system.staff.slot_x(system.local_position(position)?))
        })
    }

    pub fn playhead_point(
        &self,
        position: PlaybackPosition,
        scale: f32,
        gap: f32,
    ) -> Option<Point> {
        self.staff_point(scale, gap, |system| {
            system.staff.playhead_x(system.local_playhead(position)?)
        })
    }

    fn staff_point(
        &self,
        scale: f32,
        gap: f32,
        staff_x: impl Fn(&PageSystem) -> Option<f32>,
    ) -> Option<Point> {
        for (index, page) in self.pages.iter().enumerate() {
            for system in &page.systems {
                if let Some(staff_x) = staff_x(system) {
                    let x = (system.x + staff_x * STAFF_SPACE) * scale;
                    let y = (system.y + (STAFF_TOP + 2.0) * STAFF_SPACE) * scale
                        + index as f32 * (self.paper.size().height * scale + gap);
                    return Some(Point::new(x, y));
                }
            }
        }
        None
    }
}

#[derive(Clone, Copy)]
pub struct PageEntry {
    pub cursor: Option<ScorePosition>,
    pub duration: Duration,
    pub accidental: Accidental,
}

pub struct PageSheet<'a> {
    pub paper: Paper,
    pub page: &'a ScorePage,
    pub title: Cow<'a, str>,
    pub scale: f32,
    pub(crate) colors: PaperStyle,
    pub selection: Option<EventId>,
    pub entry: Option<PageEntry>,
    pub playhead: Option<PlaybackPosition>,
    pub sounding: SoundingNotes<'a>,
}

impl PageSheet<'_> {
    pub(crate) fn click_message(&self, pointer: Point) -> Option<Message> {
        let point = Point::new(pointer.x / self.scale, pointer.y / self.scale);
        let content = Rectangle::with_size(self.paper.size()).shrink(PAGE_MARGIN);
        if !content.contains(point) {
            return self.entry.is_none().then_some(Message::SelectEvent(None));
        }
        for system in &self.page.systems {
            let local = Point::new(
                (point.x - system.x) / STAFF_SPACE,
                (point.y - system.y) / STAFF_SPACE,
            );
            if let Some(entry) = self.entry {
                if system.bounds().contains(point) {
                    return staff_click(
                        &system.staff,
                        local,
                        system.first_measure,
                        Some((entry.duration, entry.accidental)),
                    );
                }
            } else if let Some(id) = system.staff.hit_test(local.x, local.y) {
                return Some(Message::SelectEvent(Some(id)));
            }
        }
        self.entry.is_none().then_some(Message::SelectEvent(None))
    }
}

impl Widget<Message, Theme, Renderer> for PageSheet<'_> {
    fn size(&self) -> Size<Length> {
        let Size { width, height } = self.paper.size();
        Size::new(
            Length::Fixed(width * self.scale),
            Length::Fixed(height * self.scale),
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
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let scale = self.scale;
        renderer.with_layer(clip, |renderer| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    border: self.colors.border,
                    ..renderer::Quad::default()
                },
                self.colors.background,
            );

            let inner = bounds.shrink(PAGE_MARGIN * scale);
            let Some(inside) = clip.intersection(&inner) else {
                return;
            };

            // Ledger notes and accidentals can extend beyond a system's layout box.
            renderer.with_layer(inside, |renderer| {
                for system in &self.page.systems {
                    paint_staff(
                        renderer,
                        &system.staff,
                        Point::new(bounds.x + system.x * scale, bounds.y + system.y * scale),
                        STAFF_SPACE * scale,
                        inside,
                        StaffPaint {
                            colors: self.colors,
                            selection: self.selection,
                            cursor: self
                                .entry
                                .and_then(|entry| entry.cursor)
                                .and_then(|cursor| system.local_position(cursor)),
                            playhead: self
                                .playhead
                                .and_then(|position| system.local_playhead(position)),
                            sounding: self.sounding,
                        },
                    );
                }

                for label in self.page.labels(&self.title, self.paper.size().width) {
                    page_text(
                        renderer,
                        label.content.into_owned(),
                        Point::new(
                            bounds.x + label.position.x * scale,
                            bounds.y + label.position.y * scale,
                        ),
                        label.size * scale,
                        if label.centered {
                            text::Alignment::Center
                        } else {
                            text::Alignment::Left
                        },
                        inside,
                        self.colors.label,
                    );
                }
            });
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
            && let Some(position) = cursor.position_in(layout.bounds())
            && let Some(message) = self.click_message(position)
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
            && let Some(position) = cursor.position_in(layout.bounds())
        {
            return match self.click_message(position) {
                Some(Message::InsertEvent(_)) => mouse::Interaction::Crosshair,
                Some(Message::SelectEvent(Some(_))) => mouse::Interaction::Pointer,
                _ => mouse::Interaction::default(),
            };
        }
        mouse::Interaction::default()
    }
}

fn page_text(
    renderer: &mut Renderer,
    content: String,
    position: Point,
    size: f32,
    align_x: text::Alignment,
    clip: Rectangle,
    color: Color,
) {
    renderer.fill_text(
        text::Text {
            content,
            bounds: Size::new(f32::INFINITY, size * 1.3),
            size: Pixels(size),
            line_height: text::LineHeight::Relative(1.2),
            font: fonts::ET_BOOK,
            align_x,
            align_y: alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::None,
        },
        position,
        color,
        clip,
    );
}

impl<'a> From<PageSheet<'a>> for Element<'a, Message> {
    fn from(page: PageSheet<'a>) -> Self {
        Element::new(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::STAFF_TOP;
    use crate::score::Measure;

    #[test]
    fn page_shows_all_staff_lines_and_uncropped_accidental_at_standard_density() {
        use iced::advanced::{graphics, renderer::Headless};

        use crate::edit::InsertEvent;
        use crate::layout::ACCIDENTAL_OFFSET;
        use crate::score::{EventKind, Pitch};

        graphics::text::font_system()
            .write()
            .unwrap()
            .load_font(fonts::LELAND_MUSIC.into());

        let mut score = Score::example();
        InsertEvent {
            position: ScorePosition {
                measure: 0,
                slot: 0,
            },
            kind: EventKind::Note(Pitch::E4.offset(16).with_accidental(Accidental::Sharp)),
            duration: Duration::Quarter,
        }
        .apply(&mut score)
        .unwrap();
        let preview = PageLayout::new(&score, Paper::Letter);
        let sheet = PageSheet {
            paper: preview.paper,
            page: &preview.pages[0],
            title: "Page test".into(),
            scale: 1.0,
            colors: PaperStyle {
                ink: Color::BLACK,
                ..PaperStyle::default()
            },
            selection: None,
            entry: None,
            playhead: None,
            sounding: SoundingNotes::default(),
        };
        let node = layout::Node::new(preview.paper.size());
        let visible = Size::new(460.0, 225.0);
        let system = &sheet.page.systems[0];
        let first = &system.staff.events[0];
        let note_position = Point::new(
            system.x + (first.x + 0.65) * STAFF_SPACE,
            system.y + first.y * STAFF_SPACE,
        );
        assert!(note_position.y < system.y);
        assert!(matches!(
            sheet.click_message(note_position),
            Some(Message::SelectEvent(Some(id))) if id == first.id
        ));

        for backend in ["tiny-skia", "wgpu"] {
            let renderer = iced::futures::executor::block_on(<Renderer as Headless>::new(
                fonts::ET_BOOK,
                Pixels(16.0),
                Some(backend),
            ));
            let Some(mut renderer) = renderer else {
                assert_eq!(backend, "wgpu", "software renderer unavailable");
                continue;
            };
            sheet.draw(
                &Tree::empty(),
                &mut renderer,
                &Theme::Light,
                &renderer::Style::default(),
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &Rectangle::with_size(visible),
            );
            let pixels = Size::new(visible.width as u32, visible.height as u32);
            let image = renderer.screenshot(pixels, 1.0, Color::WHITE);
            let red = |x: u32, y: u32| image[((y * pixels.width + x) * 4) as usize];
            let x = (system.x + (system.staff.end - 1.5) * STAFF_SPACE) as u32;
            for line in 0..5 {
                let y = (system.y + (STAFF_TOP + line as f32) * STAFF_SPACE) as u32;
                assert!(
                    (y - 1..=y).any(|row| red(x, row) < 150),
                    "staff line {line} on {backend}"
                );
            }

            let sharp_x = (system.x + (first.x - ACCIDENTAL_OFFSET) * STAFF_SPACE) as u32;
            let top = system.y as u32;
            assert!(
                (top - 10..top - 4).any(|row| (sharp_x..sharp_x + 6).any(|x| red(x, row) < 160)),
                "sharp extends above the system on {backend}"
            );
        }
    }

    #[test]
    fn blank_measure_and_short_score_each_fit_on_one_page() {
        let mut blank = Score::example();
        blank.tracks[0].measures = vec![Measure::default()];
        let blank_layout = PageLayout::new(&blank, Paper::Letter);
        assert_eq!(blank_layout.pages.len(), 1);
        assert_eq!(blank_layout.pages[0].systems.len(), 1);
        assert!(blank_layout.pages[0].systems[0].staff.events.is_empty());

        let score = Score::example();
        let layout = PageLayout::new(&score, Paper::Letter);
        assert_eq!(layout.pages.len(), 1);
        let system = &layout.pages[0].systems[0];
        assert_eq!(system.staff.barlines.len(), 2);
        assert_eq!(
            system.staff.events[4].id,
            score.tracks[0].measures[1].events[0].id
        );
        assert!(
            system.staff.width() * STAFF_SPACE < Paper::Letter.size().width - 2.0 * PAGE_MARGIN
        );
    }

    #[test]
    fn paper_size_controls_system_and_page_breaks_without_losing_measures() {
        let mut score = Score::example();
        score.tracks[0].measures.resize_with(24, Measure::default);

        assert_eq!(Paper::Letter.size(), Size::new(612.0, 792.0));
        assert!((Paper::A4.size().width - 595.28).abs() < 0.01);
        assert!((Paper::A4.size().height - 841.89).abs() < 0.01);
        for (paper, expected_pages) in [(Paper::Letter, 2), (Paper::A4, 1)] {
            let layout = PageLayout::new(&score, paper);
            assert_eq!(layout.pages.len(), expected_pages);
            let mut next = 0;
            for (index, page) in layout.pages.iter().enumerate() {
                assert_eq!(page.number, index + 1);
                assert_eq!(page.title_y.is_some(), index == 0);
                let mut previous_bottom = page.title_y.map_or(PAGE_MARGIN, |y| y + TITLE_BAND);
                for system in &page.systems {
                    assert_eq!(system.first_measure, next);
                    assert_eq!(system.staff.barlines.len(), 3);
                    assert!(system.y >= previous_bottom);
                    assert!(system.y + system.bounds().height <= page.footer_y);
                    assert!(
                        (system.x + system.staff.width() * STAFF_SPACE
                            - (paper.size().width - PAGE_MARGIN))
                            .abs()
                            < 0.01
                    );
                    previous_bottom = system.y + system.bounds().height;
                    next += system.staff.barlines.len();
                }
            }
            assert_eq!(next, score.tracks[0].measures.len());
        }

        let letter = PageLayout::new(&score, Paper::Letter);
        let destination = ScorePosition {
            measure: letter.pages[1].systems[0].first_measure,
            slot: 0,
        };
        let compact = letter.cursor_point(destination, 1.0, 8.0).unwrap();
        let spacious = letter.cursor_point(destination, 1.0, 24.0).unwrap();
        assert_eq!(spacious.y - compact.y, 16.0);
        let playhead = letter
            .playhead_point(
                PlaybackPosition {
                    measure: destination.measure,
                    slot: 0.0,
                },
                1.0,
                24.0,
            )
            .unwrap();
        assert_eq!(playhead, spacious);
        let zoomed = letter
            .playhead_point(
                PlaybackPosition {
                    measure: destination.measure,
                    slot: 0.0,
                },
                2.0,
                24.0,
            )
            .unwrap();
        assert_eq!(zoomed.x, spacious.x * 2.0);
        assert_eq!(zoomed.y, (spacious.y - 24.0) * 2.0 + 24.0);
    }

    #[test]
    fn first_page_renders_the_title_staff_and_footer_inside_the_margins() {
        use crate::editor_playback::{EditorPlayback, OutputMode};
        use iced::advanced::{graphics, renderer::Headless};
        use iced::time::{Duration as Elapsed, Instant};
        use notations::playback::transport::PlaybackStart;

        let fonts = [fonts::ET_BOOK_ROMAN, fonts::LELAND_MUSIC];
        for font in fonts {
            graphics::text::font_system()
                .write()
                .unwrap()
                .load_font(font.into());
        }
        let score = Score::example();
        let preview = PageLayout::new(&score, Paper::Letter);
        let mut playback = EditorPlayback::new(&score, OutputMode::Silent).unwrap();
        playback
            .start(
                &score,
                Some(PlaybackStart::Position(ScorePosition {
                    measure: 1,
                    slot: 3,
                })),
            )
            .unwrap();
        let now = Instant::now();
        playback.advance(now).unwrap();
        playback.advance(now + Elapsed::from_millis(100)).unwrap();
        let now = now + Elapsed::from_millis(125);
        playback.advance(now).unwrap();
        let visuals = playback.visuals(now).unwrap();
        let colors = PaperStyle {
            background: Color::from_rgb8(248, 245, 236),
            ..PaperStyle::default()
        };
        let sheet = PageSheet {
            paper: preview.paper,
            page: &preview.pages[0],
            title: "Page test".into(),
            scale: 1.0,
            colors,
            selection: None,
            entry: None,
            sounding: visuals.sounding,
            playhead: Some(visuals.position),
        };
        let logical = preview.paper.size();
        let node = layout::Node::new(logical);
        let mut renderer = iced::futures::executor::block_on(<Renderer as Headless>::new(
            fonts::ET_BOOK,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");
        sheet.draw(
            &Tree::empty(),
            &mut renderer,
            &Theme::Light,
            &renderer::Style::default(),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &Rectangle::with_size(logical),
        );
        let pixels = Size::new(logical.width as u32 * 2, logical.height as u32 * 2);
        let image = renderer.screenshot(pixels, 2.0, Color::WHITE);
        let margin_pixel = ((30 * pixels.width + 30) * 4) as usize;
        assert_eq!(
            &image[margin_pixel..margin_pixel + 4],
            &[248, 245, 236, 255]
        );
        let ink_at = |x: u32, y: u32| image[((y * pixels.width + x) * 4) as usize] < 160;
        let ink_near = |x: f32, y: f32, width: u32, height: u32| {
            let (x, y) = ((x * 2.0) as u32, (y * 2.0) as u32);
            (y..y + height * 2).any(|row| (x..x + width * 2).any(|col| ink_at(col, row)))
        };
        let first = &sheet.page.systems[0];
        let slot = |slot| first.staff.slot_x(ScorePosition { measure: 1, slot });
        let playhead_x = ((first.x + slot(3).midpoint(slot(4)) * STAFF_SPACE) * 2.0) as u32;
        let playhead_y = ((first.y + (STAFF_TOP - 0.5) * STAFF_SPACE) * 2.0) as u32;
        let playhead_pixel = ((playhead_y * pixels.width + playhead_x) * 4) as usize;
        assert!(image[playhead_pixel].saturating_sub(image[playhead_pixel + 1]) > 60);
        let note = &first.staff.events[4];
        let x = ((first.x + (note.x + 0.5) * STAFF_SPACE) * 2.0) as u32;
        let y = ((first.y + note.y * STAFF_SPACE) * 2.0) as u32;
        assert!((y - 8..=y + 8).any(|row| {
            let pixel = ((row * pixels.width + x) * 4) as usize;
            image[pixel].saturating_sub(image[pixel + 1]) > 100
        }));
        let middle = logical.width / 2.0;
        assert!(
            ink_near(middle - 40.0, PAGE_MARGIN, 80, 30),
            "title at top center"
        );
        assert!(
            ink_near(
                first.x + 90.0,
                first.y + STAFF_TOP * STAFF_SPACE - 1.0,
                20,
                3
            ),
            "staff line inside page"
        );
        assert!(
            ink_near(middle - 10.0, sheet.page.footer_y, 20, 15),
            "page number at bottom center"
        );
        assert!(
            !ink_near(2.0, first.y, 34, first.bounds().height as u32),
            "blank page margin beside staff"
        );
    }
}
