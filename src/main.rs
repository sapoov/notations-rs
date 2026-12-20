mod document;
mod editor_playback;
mod engraving;
mod fonts;
mod layout;
mod page;
mod pdf;
mod project;
mod score_scroll;
#[cfg(target_os = "macos")]
mod speaker_output;
mod staff;
mod ui;

#[cfg(target_os = "macos")]
use notations::playback::{
    FrameTimeline,
    vst3_host::{InstrumentEditor, render_track},
};
#[cfg(target_os = "macos")]
use std::collections::HashMap;

use iced::widget::{Id, operation, scrollable};
use iced::{Point, Size, Subscription, Task, keyboard, time::Instant, window};
use notations::{edit, playback::transport::PlaybackStart, score};

#[cfg(test)]
use page::{PageEntry, PageSheet};

use document::{Document, FileAction, FileMessage};
use edit::{InsertError, InsertEvent, ScoreChange, ScorePosition};
use editor_playback::{EditorPlayback, OutputMode, PlaybackAction};
use layout::{STAFF_MIDDLE, StaffLayout, slot_x};
use page::{PageLayout, Paper};
use score::{Accidental, Duration, Dynamic, EventId, EventKind, Instrument, Measure, Pitch, Score};
use score_scroll::{FollowPlayback, ScoreViewport, ScrollGeometry, reveal_offset};
use staff::Zoom;
use ui::{Control, Menu, MenuAction, PATH_INPUT, theme::UiTheme};
const SCORE_SCROLL: Id = Id::new("score-scroll");
const PAGE_SCROLL: Id = Id::new("page-scroll");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EditFocus {
    track: usize,
    selection: Option<EventId>,
    cursor: Option<ScorePosition>,
}

struct HistoryEntry {
    change: ScoreChange,
    revision: u64,
    before: EditFocus,
    after: EditFocus,
}

struct App {
    theme: UiTheme,
    document: Document,
    next_revision: u64,
    score: Score,
    available_instruments: Vec<Instrument>,
    #[cfg(target_os = "macos")]
    instrument_editors: HashMap<usize, (String, InstrumentEditor)>,
    layout: StaffLayout,
    preview: Option<PageLayout>,
    paper: Paper,
    page_zoom: Zoom,
    focus: EditFocus,
    zoom: Zoom,
    entering: bool,
    duration: Duration,
    accidental: Accidental,
    entry_error: Option<InsertError>,
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    hovered_control: Option<Control>,
    open_menu: Option<Menu>,
    viewport: ScoreViewport,
    page_viewport: ScoreViewport,
    follow_playback: FollowPlayback,
    playback: Option<EditorPlayback>,
    playback_output: OutputMode,
    playback_feedback: Option<String>,
}

impl Default for App {
    fn default() -> Self {
        let mut score = Score::example();
        let cursor = Some(ScorePosition {
            measure: score.tracks[0].measures.len(),
            slot: 0,
        });
        score.tracks[0].measures.push(Measure::default());
        let layout = StaffLayout::new(&score);
        Self {
            theme: UiTheme::default(),
            document: Document::default(),
            next_revision: 1,
            score,
            available_instruments: vec![Instrument::BuiltIn],
            #[cfg(target_os = "macos")]
            instrument_editors: HashMap::new(),
            layout,
            preview: None,
            paper: Paper::default(),
            page_zoom: Zoom::default(),
            focus: EditFocus {
                track: 0,
                selection: None,
                cursor,
            },
            zoom: Zoom::default(),
            entering: false,
            duration: Duration::Quarter,
            accidental: Accidental::Natural,
            entry_error: None,
            undo: Vec::new(),
            redo: Vec::new(),
            hovered_control: None,
            open_menu: None,
            viewport: ScoreViewport::default(),
            page_viewport: ScoreViewport::default(),
            follow_playback: FollowPlayback::Off,
            playback: None,
            playback_output: OutputMode::Silent,
            playback_feedback: None,
        }
    }
}

#[derive(Debug, Clone)]
enum Message {
    File(FileMessage),
    SetPreview(bool),
    SetPaper(Paper),
    SetPageZoom(Zoom),
    SelectEvent(Option<EventId>),
    SetZoom(Zoom),
    SetEntry(bool),
    SetDuration(Duration),
    SetAccidental(Accidental),
    SetDynamic(Option<Dynamic>),
    AddMeasure,
    AddTrack,
    SetTrack(usize),
    SetInstrument(Instrument),
    #[cfg(target_os = "macos")]
    OpenInstrumentEditor,
    MoveCursor(CursorDirection),
    EnterAtCursor(EventKind),
    InsertEvent(InsertEvent),
    Undo,
    Redo,
    HoverControl(Control, bool),
    MenuOpened(Menu),
    MenuClosed(Menu),
    SelectMenu(Menu, MenuAction),
    Scrolled(scrollable::Viewport),
    PageScrolled(scrollable::Viewport),
    PanStarted,
    Playback(PlaybackAction),
    PlaybackFrame(Instant),
    ToggleFollowPlayback,
}

#[derive(Debug, Clone, Copy)]
enum CursorDirection {
    Left,
    Right,
}

fn main() -> iced::Result {
    let mut application = iced::application(App::boot, App::update_and_reveal, App::view)
        .title("Notation")
        .subscription(App::subscription)
        .window_size(Size::new(960.0, 420.0))
        .theme(|app: &App| app.theme.window.clone())
        .style(|_, theme| ui::theme::window_style(theme))
        .default_font(fonts::ET_BOOK);
    for font in fonts::BUNDLED {
        application = application.font(font);
    }
    application.run()
}

impl App {
    fn subscription(&self) -> Subscription<Message> {
        let keyboard = keyboard::listen().filter_map(key_message);
        if self
            .playback
            .as_ref()
            .is_some_and(EditorPlayback::is_active)
        {
            Subscription::batch([keyboard, window::frames().map(Message::PlaybackFrame)])
        } else {
            keyboard
        }
    }

    fn boot() -> Self {
        Self {
            document: Document::session(),
            available_instruments: installed_instruments(),
            #[cfg(target_os = "macos")]
            playback_output: OutputMode::Speakers,
            ..Self::default()
        }
    }

    fn revision(&self) -> u64 {
        self.undo.last().map_or(0, |entry| entry.revision)
    }

    fn update_and_reveal(&mut self, message: Message) -> Task<Message> {
        let before = self.focus.cursor;
        let dialog_was_open = self.document.dialog_open();
        let preview_was_open = self.preview.is_some();
        let had_page_viewport = self.page_viewport.geometry().is_some();
        let now = match &message {
            Message::PlaybackFrame(now) => *now,
            _ => Instant::now(),
        };
        let revision = self.revision();
        let reveal = matches!(
            message,
            Message::SetEntry(true)
                | Message::SetTrack(_)
                | Message::SetZoom(_)
                | Message::SetPreview(_)
                | Message::SetPageZoom(_)
                | Message::SetPaper(_)
        );
        self.update(message);

        if revision != self.revision() {
            self.sync_recovery();
        }
        if !dialog_was_open && self.document.dialog_open() {
            self.viewport.clear_request();
            self.page_viewport.clear_request();
            return operation::focus(PATH_INPUT);
        }

        if self.follow_playback == FollowPlayback::On
            && !self.document.dialog_open()
            && let Some(playhead) = self
                .playback
                .as_ref()
                .and_then(|playback| playback.playhead(now))
        {
            if let Some(preview) = &self.preview {
                if let Some(point) = preview.playhead_point(
                    playhead,
                    self.page_zoom.scale(),
                    self.theme.layout.page_gap,
                ) && let Some(offset) = self.page_viewport.follow(self.page_canvas_point(point))
                {
                    self.page_viewport.expect_scroll(offset);
                    return operation::scroll_to(PAGE_SCROLL, offset);
                }
            } else if let Some(x) = self.layout.playhead_x(playhead)
                && let Some(offset) = self.viewport.follow(self.continuous_point(x))
            {
                self.viewport.expect_scroll(offset);
                return operation::scroll_to(SCORE_SCROLL, offset);
            }
            return Task::none();
        }

        if !self.document.dialog_open()
            && let (Some(preview), Some(viewport)) = (&self.preview, self.page_viewport.geometry())
        {
            let current = viewport.offset;
            let mut x = dialog_was_open.then_some(current.x);
            let mut y = dialog_was_open.then_some(current.y);
            if self.entering
                && (before != self.focus.cursor || reveal || !had_page_viewport || dialog_was_open)
                && let Some(cursor) = self.focus.cursor
                && let Some(point) =
                    preview.cursor_point(cursor, self.page_zoom.scale(), self.theme.layout.page_gap)
            {
                let point = self.page_canvas_point(point);
                let size = viewport.size;
                let space = 12.0 * self.page_zoom.scale();
                x = reveal_offset(point.x, current.x, size.width, space).or(x);
                y = reveal_offset(point.y, current.y, size.height, space).or(y);
            }
            if x.is_some() || y.is_some() {
                let offset = scrollable::AbsoluteOffset { x, y };
                self.page_viewport.expect_scroll(offset);
                return operation::scroll_to(PAGE_SCROLL, offset);
            }
        }

        if self.preview.is_none()
            && !self.document.dialog_open()
            && let Some(viewport) = self.viewport.geometry()
        {
            let current = viewport.offset;
            let returning = dialog_was_open || preview_was_open;
            let mut x = returning.then_some(current.x);
            let mut y = returning.then_some(current.y);
            if self.entering
                && (before != self.focus.cursor || reveal || returning)
                && let Some(cursor) = self.focus.cursor
            {
                let space = self.zoom.staff_space();
                let point = self.continuous_point(slot_x(cursor));
                x = reveal_offset(point.x, current.x, viewport.size.width, space).or(x);
                y = reveal_offset(point.y, current.y, viewport.size.height, space).or(y);
            }
            if x.is_some() || y.is_some() {
                let offset = scrollable::AbsoluteOffset { x, y };
                self.viewport.expect_scroll(offset);
                return operation::scroll_to(SCORE_SCROLL, offset);
            }
        }

        Task::none()
    }

    fn page_canvas_point(&self, point: Point) -> Point {
        let inset = self.theme.layout.page_inset;
        point + iced::Vector::new(inset, inset)
    }

    fn dynamic_target(&self) -> Option<ScorePosition> {
        let track = &self.score.tracks[self.focus.track];
        self.focus
            .selection
            .and_then(|selected| {
                track
                    .measures
                    .iter()
                    .enumerate()
                    .find_map(|(measure, contents)| {
                        contents
                            .events
                            .iter()
                            .find(|event| event.id == selected)
                            .map(|event| ScorePosition {
                                measure,
                                slot: event.start_slot,
                            })
                    })
            })
            .or(self.focus.cursor)
            .filter(|position| position.measure < track.measures.len())
    }

    fn continuous_point(&self, x: f32) -> Point {
        let space = self.zoom.staff_space();
        Point::new(x * space, STAFF_MIDDLE * space)
    }

    fn update(&mut self, message: Message) {
        match message {
            Message::PlaybackFrame(now) => {
                if let Some(playback) = &mut self.playback
                    && let Err(error) = playback.advance(now)
                {
                    self.playback_feedback = Some(error);
                    if playback.failed() {
                        self.playback = None;
                    }
                }
            }
            Message::File(message) => {
                self.open_menu = None;
                self.update_file(message);
            }
            Message::SetEntry(false) if self.document.dialog_open() => {
                self.update_file(FileMessage::Action(FileAction::Cancel));
            }
            Message::Scrolled(viewport) => self.observe_score_scroll(viewport.into(), false),
            Message::PageScrolled(viewport) => self.observe_score_scroll(viewport.into(), true),
            Message::HoverControl(control, true) => self.hovered_control = Some(control),
            Message::HoverControl(control, false) => {
                if self.hovered_control == Some(control) {
                    self.hovered_control = None;
                }
            }
            Message::MenuOpened(menu) if !self.document.dialog_open() => {
                self.open_menu = Some(menu)
            }
            Message::MenuClosed(menu) if self.open_menu == Some(menu) => self.open_menu = None,
            Message::SelectMenu(menu, action) if self.open_menu == Some(menu) => {
                self.open_menu = None;
                self.update(action.message());
            }
            Message::MenuOpened(_) | Message::MenuClosed(_) | Message::SelectMenu(_, _) => {}
            _ if self.document.dialog_open() => {}
            Message::PanStarted => self.suspend_follow_playback(),
            Message::ToggleFollowPlayback => self.follow_playback = self.follow_playback.toggle(),
            Message::Playback(action) => {
                self.playback_feedback = self.update_playback(action).err();
            }
            Message::SetPreview(preview) => {
                self.hovered_control = None;
                self.viewport.clear_request();
                self.page_viewport = ScoreViewport::default();
                self.preview = preview
                    .then(|| PageLayout::for_track(&self.score, self.paper, self.focus.track));
            }
            Message::SetPaper(paper) => {
                self.paper = paper;
                if self.preview.is_some() {
                    self.preview =
                        Some(PageLayout::for_track(&self.score, paper, self.focus.track));
                }
            }
            Message::SetPageZoom(zoom) => self.page_zoom = zoom,
            Message::SelectEvent(selection) => {
                self.focus.selection = selection;
                if let Some(EventKind::Note(pitch)) = selection
                    .and_then(|id| self.score.event(id))
                    .map(|event| event.kind)
                {
                    self.audition_note(pitch);
                }
            }
            Message::SetZoom(zoom) => self.zoom = zoom,
            Message::SetEntry(entering) => {
                self.entering = entering;
                self.entry_error = None;
            }
            Message::SetDuration(duration) if self.entering => {
                self.duration = duration;
                self.entry_error = None;
            }
            Message::SetDuration(_) => {}
            Message::SetAccidental(accidental) if self.entering => {
                self.accidental = accidental;
                self.entry_error = None;
            }
            Message::SetAccidental(_) => {}
            Message::SetDynamic(after) => {
                if let Some(position) = self.dynamic_target() {
                    let track = self.focus.track;
                    let before = self.score.tracks[track].measures[position.measure]
                        .dynamics
                        .get(&position.slot)
                        .copied();
                    if before != after {
                        let change = ScoreChange::SetDynamic {
                            track,
                            position,
                            before,
                            after,
                        };
                        change.redo(&mut self.score);
                        self.record_change(change, self.focus);
                        self.refresh_edit(self.focus);
                    }
                }
            }
            Message::AddTrack => {
                let change = ScoreChange::AppendTrack;
                change.redo(&mut self.score);
                let after = EditFocus {
                    track: self.score.tracks.len() - 1,
                    selection: None,
                    cursor: Some(ScorePosition {
                        measure: 0,
                        slot: 0,
                    }),
                };
                self.record_change(change, after);
                self.refresh_edit(after);
            }
            Message::SetTrack(track) => {
                if track < self.score.tracks.len() && track != self.focus.track {
                    self.refresh_edit(EditFocus {
                        track,
                        selection: None,
                        ..self.focus
                    });
                }
            }
            #[cfg(target_os = "macos")]
            Message::OpenInstrumentEditor => {
                self.playback_feedback = self.open_instrument_editor().err();
            }
            Message::SetInstrument(after) => {
                let track = self.focus.track;
                let before = &self.score.tracks[track].instrument;
                if *before != after && self.available_instruments.contains(&after) {
                    let change = ScoreChange::SetInstrument {
                        track,
                        before: before.clone(),
                        after,
                    };
                    change.redo(&mut self.score);
                    self.record_change(change, self.focus);
                }
            }
            Message::AddMeasure => {
                let position = ScorePosition {
                    measure: self.score.measure_count(),
                    slot: 0,
                };
                let change = ScoreChange::AppendMeasure;
                change.redo(&mut self.score);
                let after = EditFocus {
                    cursor: self.focus.cursor.or(Some(position)),
                    ..self.focus
                };
                self.record_change(change, after);
                self.refresh_edit(after);
            }
            Message::MoveCursor(direction) if self.entering => {
                let count = self.score.measure_count();
                let next = match direction {
                    CursorDirection::Left => self
                        .focus
                        .cursor
                        .unwrap_or(ScorePosition {
                            measure: count,
                            slot: 0,
                        })
                        .previous_slot(),
                    CursorDirection::Right => self
                        .focus
                        .cursor
                        .and_then(|cursor| cursor.advance(Duration::Eighth, count)),
                };
                if let Some(cursor) = next {
                    self.focus.cursor = Some(cursor);
                    self.focus.selection = None;
                    self.entry_error = None;
                }
            }
            Message::MoveCursor(_) => {}
            Message::EnterAtCursor(kind) => {
                if let Some(position) = self.focus.cursor {
                    let kind = match kind {
                        EventKind::Note(pitch) => {
                            EventKind::Note(pitch.with_accidental(self.accidental))
                        }
                        EventKind::Rest => EventKind::Rest,
                    };
                    self.insert_event(InsertEvent {
                        position,
                        kind,
                        duration: self.duration,
                    });
                }
            }
            Message::InsertEvent(edit) => self.insert_event(edit),
            Message::Undo => {
                if let Some(entry) = self.undo.pop() {
                    entry.change.undo(&mut self.score);
                    self.invalidate_playback();
                    self.refresh_edit(entry.before);
                    self.redo.push(entry);
                }
            }
            Message::Redo => {
                if let Some(entry) = self.redo.pop() {
                    entry.change.redo(&mut self.score);
                    self.invalidate_playback();
                    self.refresh_edit(entry.after);
                    self.undo.push(entry);
                }
            }
        }
    }

    fn observe_score_scroll(&mut self, geometry: ScrollGeometry, page: bool) {
        let viewport = if page {
            &mut self.page_viewport
        } else {
            &mut self.viewport
        };
        if viewport.observe(geometry) && page == self.preview.is_some() {
            self.suspend_follow_playback();
        }
    }

    fn suspend_follow_playback(&mut self) {
        use notations::playback::transport::TransportState;

        if self.follow_playback == FollowPlayback::On
            && !self.document.dialog_open()
            && self.playback.as_ref().is_some_and(|playback| {
                let report = playback.report();
                !report.needs_score
                    && matches!(
                        report.state,
                        TransportState::Playing | TransportState::Paused
                    )
            })
        {
            self.follow_playback = FollowPlayback::Suspended;
        }
    }

    fn insert_event(&mut self, edit: InsertEvent) {
        if !self.entering {
            return;
        }

        match edit.apply_to(&mut self.score, self.focus.track) {
            Ok(applied) => {
                let after = EditFocus {
                    track: self.focus.track,
                    selection: Some(applied.event.id),
                    cursor: edit
                        .position
                        .advance(edit.duration, self.score.measure_count()),
                };
                if applied.changed() {
                    self.record_change(ScoreChange::Event(applied), after);
                }
                self.refresh_edit(after);
                if let EventKind::Note(pitch) = edit.kind {
                    self.audition_note(pitch);
                }
            }
            Err(error) => self.entry_error = Some(error),
        }
    }

    fn record_change(&mut self, change: ScoreChange, after: EditFocus) {
        self.undo.push(HistoryEntry {
            change,
            revision: self.next_revision,
            before: self.focus,
            after,
        });
        self.next_revision += 1;
        self.redo.clear();
        self.invalidate_playback();
    }

    fn playback_start(&self) -> Option<PlaybackStart> {
        self.focus.selection.map(PlaybackStart::Event).or_else(|| {
            self.focus
                .cursor
                .filter(|_| self.entering)
                .map(PlaybackStart::Position)
        })
    }

    fn update_playback(&mut self, action: PlaybackAction) -> Result<(), String> {
        let start = match action {
            #[cfg(target_os = "macos")]
            PlaybackAction::SetOutput(output) => {
                if self.playback_output != output {
                    self.playback = None;
                    self.playback_output = output;
                }
                return Ok(());
            }
            PlaybackAction::Pause => {
                return self.playback.as_mut().map_or(Ok(()), EditorPlayback::pause);
            }
            PlaybackAction::Stop => {
                return self.playback.as_mut().map_or(Ok(()), EditorPlayback::stop);
            }
            PlaybackAction::Play => None,
            PlaybackAction::PlayFromSelection => Some(
                self.playback_start()
                    .ok_or("Select a note or rest or place the entry cursor.")?,
            ),
        };
        self.ensure_playback()?;
        let playback = self.playback.as_mut().expect("playback initialized");
        #[cfg(target_os = "macos")]
        {
            let editors = &mut self.instrument_editors;
            let use_editors = !editors.is_empty() && self.playback_output == OutputMode::Speakers;
            let mut renderer = |path: &str, timeline: &FrameTimeline, index: usize| {
                if let Some((assigned, editor)) = editors.get_mut(&index)
                    && assigned == path
                {
                    return editor.render(timeline, index);
                }
                render_track(path, timeline, index)
            };
            playback.start_with_renderer(&self.score, start, use_editors.then_some(&mut renderer))
        }
        #[cfg(not(target_os = "macos"))]
        playback.start(&self.score, start)
    }

    #[cfg(target_os = "macos")]
    fn open_instrument_editor(&mut self) -> Result<(), String> {
        let track = self.focus.track;
        let Instrument::Vst3(path) = &self.score.tracks[track].instrument else {
            return Ok(());
        };
        if let Some((assigned, editor)) = self.instrument_editors.get(&track)
            && assigned == path
        {
            editor.show();
            return Ok(());
        }
        let name = std::path::Path::new(path)
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("VST3");
        let title = format!("Track {} · {name}", track + 1);
        let editor = InstrumentEditor::open(path, &title)
            .map_err(|error| format!("Could not open {name}. {error}"))?;
        self.instrument_editors
            .insert(track, (path.clone(), editor));
        Ok(())
    }

    fn ensure_playback(&mut self) -> Result<(), String> {
        if self.playback.as_ref().is_some_and(EditorPlayback::failed) {
            self.playback = None;
        }
        if self.playback.is_none() {
            self.playback = Some(EditorPlayback::new(&self.score, self.playback_output)?);
        }
        Ok(())
    }

    fn audition_note(&mut self, pitch: Pitch) {
        self.playback_feedback = self
            .ensure_playback()
            .and_then(|()| {
                self.playback
                    .as_mut()
                    .expect("playback initialized")
                    .audition(pitch)
            })
            .err();
    }

    fn invalidate_playback(&mut self) {
        #[cfg(target_os = "macos")]
        self.instrument_editors.retain(|&track, (path, _)| {
            matches!(self.score.tracks.get(track).map(|track| &track.instrument),
                Some(Instrument::Vst3(assigned)) if assigned == path)
        });
        self.playback_feedback = self
            .playback
            .as_mut()
            .and_then(|playback| playback.invalidate().err());
    }

    fn refresh_edit(&mut self, focus: EditFocus) {
        self.layout = StaffLayout::for_track(&self.score, focus.track);
        if self.preview.is_some() {
            self.preview = Some(PageLayout::for_track(&self.score, self.paper, focus.track));
        }
        self.focus = focus;
        self.entry_error = None;
    }
}

fn installed_instruments() -> Vec<Instrument> {
    let mut instruments = vec![Instrument::BuiltIn];
    #[cfg(target_os = "macos")]
    instruments.extend(
        notations::playback::vst3_host::installed_bundles()
            .into_iter()
            .map(Instrument::Vst3),
    );
    instruments
}

fn key_message(event: keyboard::Event) -> Option<Message> {
    let keyboard::Event::KeyPressed {
        key,
        modifiers,
        repeat: false,
        ..
    } = event
    else {
        return None;
    };

    if modifiers.alt() {
        return None;
    }
    if modifiers.intersects(keyboard::Modifiers::CTRL | keyboard::Modifiers::LOGO) {
        return match key.as_ref() {
            keyboard::Key::Character(key) if key.eq_ignore_ascii_case("p") => {
                Some(Message::File(FileMessage::Action(FileAction::Print)))
            }
            keyboard::Key::Character(key) if key.eq_ignore_ascii_case("o") => {
                Some(Message::File(FileMessage::Action(FileAction::Open)))
            }
            keyboard::Key::Character(key) if key.eq_ignore_ascii_case("s") => {
                let action = if modifiers.shift() {
                    FileAction::SaveAs
                } else {
                    FileAction::Save
                };
                Some(Message::File(FileMessage::Action(action)))
            }
            keyboard::Key::Character(key) if key.eq_ignore_ascii_case("z") => {
                Some(if modifiers.shift() {
                    Message::Redo
                } else {
                    Message::Undo
                })
            }
            keyboard::Key::Character(key)
                if key.eq_ignore_ascii_case("y") && !modifiers.shift() =>
            {
                Some(Message::Redo)
            }
            _ => None,
        };
    }

    match key.as_ref() {
        keyboard::Key::Named(keyboard::key::Named::Escape) => Some(Message::SetEntry(false)),
        keyboard::Key::Named(keyboard::key::Named::ArrowLeft) => {
            Some(Message::MoveCursor(CursorDirection::Left))
        }
        keyboard::Key::Named(keyboard::key::Named::ArrowRight) => {
            Some(Message::MoveCursor(CursorDirection::Right))
        }
        keyboard::Key::Character("1") => Some(Message::SetDuration(Duration::Whole)),
        keyboard::Key::Character("2") => Some(Message::SetDuration(Duration::Half)),
        keyboard::Key::Character("3") => Some(Message::SetDuration(Duration::Quarter)),
        keyboard::Key::Character("4") => Some(Message::SetDuration(Duration::Eighth)),
        keyboard::Key::Character("-") => Some(Message::SetAccidental(Accidental::Flat)),
        keyboard::Key::Character("0") => Some(Message::SetAccidental(Accidental::Natural)),
        keyboard::Key::Character("=") => Some(Message::SetAccidental(Accidental::Sharp)),
        keyboard::Key::Character(letter) if letter.eq_ignore_ascii_case("m") => {
            Some(Message::AddMeasure)
        }
        keyboard::Key::Character(letter) if letter.eq_ignore_ascii_case("r") => {
            Some(Message::EnterAtCursor(EventKind::Rest))
        }
        keyboard::Key::Character(letter) => {
            Pitch::from_key(letter).map(|pitch| Message::EnterAtCursor(EventKind::Note(pitch)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notations::playback::transport::TransportState;

    #[test]
    fn dynamics_on_a_selected_note_update_both_views_and_carry_into_the_next_measure() {
        use notations::playback::{PlaybackEvent, Timeline};

        let mut app = App::default();
        let selected = app.score.tracks[0].measures[0].events[2];
        app.update(Message::SetPreview(true));
        app.update(Message::SelectEvent(Some(selected.id)));
        app.update(Message::SetDynamic(Some(Dynamic::Piano)));

        let (x, dynamic) = app.layout.dynamics[0];
        assert_eq!(x, app.layout.events[2].x);
        assert_eq!(dynamic, Dynamic::Piano);
        let page_staff = &app.preview.as_ref().unwrap().pages[0].systems[0].staff;
        assert_eq!(page_staff.dynamics, [(page_staff.events[2].x, dynamic)]);

        let timeline = Timeline::from_score(&app.score, &[]).unwrap();
        let attacks = timeline
            .events()
            .iter()
            .filter_map(|entry| match entry.event {
                PlaybackEvent::NoteOn(note) => Some(note.dynamic),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            attacks,
            [
                None,
                None,
                Some(Dynamic::Piano),
                Some(Dynamic::Piano),
                Some(Dynamic::Piano),
                Some(Dynamic::Piano)
            ]
        );

        app.update(Message::Undo);
        assert!(app.layout.dynamics.is_empty());
        app.update(Message::Redo);
        assert_eq!(app.layout.dynamics, [(x, dynamic)]);
        app.update(Message::SetDynamic(None));
        assert!(app.layout.dynamics.is_empty());
        app.update(Message::Undo);
        assert_eq!(app.layout.dynamics, [(x, dynamic)]);
    }

    #[test]
    fn follow_playback_scrolls_both_views_and_resumes_only_when_requested() {
        for page in [false, true] {
            let mut app = App::default();
            for _ in 0..24 {
                app.update(Message::AddMeasure);
            }
            app.update(Message::SetPreview(page));
            app.update(Message::SetEntry(true));
            app.focus.cursor = Some(ScorePosition {
                measure: 24,
                slot: 0,
            });
            app.update(Message::Playback(PlaybackAction::PlayFromSelection));

            let mut viewport = ScrollGeometry {
                size: Size::new(360.0, 240.0),
                content: if let Some(preview) = &app.preview {
                    let paper = preview.paper.size();
                    Size::new(
                        paper.width,
                        (paper.height + app.theme.layout.page_gap) * preview.pages.len() as f32,
                    )
                } else {
                    Size::new(app.layout.width() * app.zoom.staff_space(), 336.0)
                },
                offset: scrollable::AbsoluteOffset {
                    x: 0.0,
                    y: if page { 0.0 } else { 96.0 },
                },
            };
            app.observe_score_scroll(viewport, page);
            let now = Instant::now();
            assert_eq!(
                app.update_and_reveal(Message::PlaybackFrame(now)).units(),
                0
            );

            let position = app.playback.as_ref().unwrap().playhead(now).unwrap();
            let target = if let Some(preview) = &app.preview {
                let point = preview
                    .playhead_point(position, app.page_zoom.scale(), app.theme.layout.page_gap)
                    .unwrap();
                app.page_viewport
                    .follow(app.page_canvas_point(point))
                    .unwrap()
            } else {
                let x = app.layout.playhead_x(position).unwrap();
                let target = app.viewport.follow(app.continuous_point(x)).unwrap();
                assert!(target.y.is_some_and(|offset| offset < viewport.offset.y));
                target
            };
            app.update(Message::MenuOpened(Menu::Playback));
            assert_eq!(
                app.update_and_reveal(Message::SelectMenu(
                    Menu::Playback,
                    MenuAction::ToggleFollowPlayback
                ))
                .units(),
                1
            );
            viewport.offset.x = target.x.unwrap_or(0.0);
            viewport.offset.y = target.y.unwrap_or(0.0);
            app.observe_score_scroll(viewport, page);
            assert_eq!(app.follow_playback, FollowPlayback::On);

            let manual = if page {
                &mut viewport.offset.y
            } else {
                &mut viewport.offset.x
            };
            assert!(*manual > 180.0);
            *manual -= 180.0;
            app.observe_score_scroll(viewport, page);
            assert_eq!(app.follow_playback, FollowPlayback::Suspended);
            assert_eq!(
                app.update_and_reveal(Message::PlaybackFrame(now)).units(),
                0
            );
            assert_eq!(
                app.update_and_reveal(Message::ToggleFollowPlayback).units(),
                1
            );
            assert_eq!(app.follow_playback, FollowPlayback::On);
        }
    }

    #[test]
    fn silent_playback_uses_selection_and_keeps_its_clock_across_views_and_pause() {
        let mut app = App::default();
        let note = app.score.tracks[0].measures[1].events[0].id;
        app.update(Message::SelectEvent(Some(note)));
        app.update(Message::Playback(PlaybackAction::PlayFromSelection));
        assert_eq!(app.playback.as_ref().unwrap().report().frame, 96_000);

        let start = Instant::now();
        let step = iced::time::Duration::from_millis(50);
        app.update(Message::PlaybackFrame(start));
        app.update(Message::SetPreview(true));
        app.update(Message::PlaybackFrame(start + step));
        assert_eq!(app.playback.as_ref().unwrap().report().frame, 98_400);
        let position = app
            .playback
            .as_ref()
            .unwrap()
            .playhead(start + step)
            .unwrap();
        assert_eq!(position.measure, 1);
        assert!((position.slot - 0.2).abs() < 0.001);
        assert_eq!(app.focus.selection, Some(note));

        app.update(Message::Playback(PlaybackAction::Pause));
        app.update(Message::PlaybackFrame(start + step * 2));
        let paused = app.playback.as_ref().unwrap().report();
        assert_eq!(paused.state, TransportState::Paused);
        assert_eq!(paused.frame, 98_400);
        assert_eq!(
            app.playback.as_ref().unwrap().playhead(start + step * 2),
            Some(position)
        );

        app.update(Message::Playback(PlaybackAction::Play));
        app.update(Message::PlaybackFrame(start + step * 3));
        app.update(Message::PlaybackFrame(start + step * 4));
        assert_eq!(app.playback.as_ref().unwrap().report().frame, 100_800);
        app.update(Message::Playback(PlaybackAction::Stop));
        app.update(Message::PlaybackFrame(start + step * 5));
        let stopped = app.playback.as_ref().unwrap().report();
        assert_eq!(stopped.state, TransportState::Stopped);
        assert_eq!(stopped.frame, 0);
        assert_eq!(
            app.playback.as_ref().unwrap().playhead(start + step * 5),
            None
        );
    }

    #[test]
    fn only_committed_edits_invalidate_playback_and_undo_and_redo_rebuild() {
        let mut app = App::default();
        let note = app.score.tracks[0].measures[0].events[0];
        app.update(Message::Playback(PlaybackAction::Play));
        app.update(Message::SetEntry(true));
        let same_note = InsertEvent {
            position: ScorePosition {
                measure: 0,
                slot: 0,
            },
            kind: note.kind,
            duration: note.duration,
        };
        app.update(Message::InsertEvent(same_note));
        app.update(Message::InsertEvent(InsertEvent {
            position: ScorePosition {
                measure: 0,
                slot: 7,
            },
            ..same_note
        }));
        assert_eq!(app.revision(), 0);
        assert!(!app.playback.as_ref().unwrap().report().needs_score);

        let start = Instant::now();
        app.update(Message::PlaybackFrame(start));
        let step = iced::time::Duration::from_millis(50);
        let mut now = start + step;
        app.update(Message::PlaybackFrame(now));
        app.update(Message::InsertEvent(InsertEvent {
            kind: EventKind::Rest,
            ..same_note
        }));
        assert_eq!(
            app.playback.as_ref().unwrap().report().state,
            TransportState::Stopping
        );
        assert!(app.playback.as_ref().unwrap().report().needs_score);

        for change in [Message::Undo, Message::Redo, Message::AddMeasure] {
            app.update(Message::Playback(PlaybackAction::PlayFromSelection));
            for _ in 0..3 {
                now += step;
                app.update(Message::PlaybackFrame(now));
            }
            assert!(!app.playback.as_ref().unwrap().report().needs_score);
            app.update(change);
            assert!(app.playback.as_ref().unwrap().report().needs_score);
        }
        assert_eq!(
            app.score.tracks[0].measures[0].events[0].kind,
            EventKind::Rest
        );
        assert_eq!(app.score.tracks[0].measures.len(), 4);
        assert!(app.playback_feedback.is_none());
    }

    #[test]
    fn tracks_edit_independently_and_undo_restores_the_affected_track() {
        let mut app = App::default();
        app.update(Message::SetPreview(true));
        app.update(Message::AddTrack);
        assert_eq!(app.focus.track, 1);
        assert!(
            app.score.tracks[1]
                .measures
                .iter()
                .all(|measure| measure.events.is_empty())
        );
        assert_eq!(app.score.tracks[1].instrument, Instrument::BuiltIn);
        assert!(
            app.preview.as_ref().unwrap().pages[0].systems[0]
                .staff
                .events
                .is_empty()
        );

        app.update(Message::SetEntry(true));
        app.update(Message::EnterAtCursor(EventKind::Note(Pitch::E4)));
        let event = app.score.tracks[1].measures[0].events[0];
        assert_ne!(app.score.tracks[0].measures[0].events[0].id, event.id);

        let instrument = Instrument::Vst3("/fixture/Example.vst3".to_owned());
        app.available_instruments.push(instrument.clone());
        app.update(Message::SetInstrument(instrument.clone()));
        app.update(Message::SetTrack(0));
        assert_eq!(app.score.tracks[0].instrument, Instrument::BuiltIn);
        app.update(Message::Undo);
        assert_eq!(app.focus.track, 1);
        assert_eq!(app.score.tracks[1].instrument, Instrument::BuiltIn);
        app.update(Message::Redo);
        assert_eq!(app.score.tracks[1].instrument, instrument);

        let measures = app.score.measure_count();
        app.update(Message::AddMeasure);
        assert!(
            app.score
                .tracks
                .iter()
                .all(|track| track.measures.len() == measures + 1)
        );
        app.update(Message::Undo);
        assert!(
            app.score
                .tracks
                .iter()
                .all(|track| track.measures.len() == measures)
        );
        app.update(Message::Undo);
        app.update(Message::Undo);
        assert!(app.score.tracks[1].measures[0].events.is_empty());
        app.update(Message::Undo);
        assert_eq!(app.score.tracks.len(), 1);
        assert_eq!(app.focus.track, 0);
    }

    #[test]
    fn entry_and_selection_audition_notes_and_leave_rests_silent() {
        let mut app = App::default();
        app.update(Message::SetEntry(true));
        let position = app.focus.cursor.unwrap();
        app.update(Message::EnterAtCursor(EventKind::Rest));
        let rest = app.focus.selection.unwrap();
        app.update(Message::SelectEvent(Some(rest)));
        assert!(app.playback.is_none());

        app.update(Message::EnterAtCursor(EventKind::Note(Pitch::E4)));
        let note = app.focus.selection.unwrap();
        let playing_preview = |app: &App| app.playback.as_ref().unwrap().is_active();
        assert!(playing_preview(&app));
        let start = Instant::now();
        for slice in 0..4 {
            app.update(Message::PlaybackFrame(
                start + iced::time::Duration::from_millis(slice * 100),
            ));
        }
        assert!(!playing_preview(&app));

        app.update(Message::InsertEvent(InsertEvent {
            position: ScorePosition {
                slot: 7,
                ..position
            },
            kind: EventKind::Note(Pitch::E4),
            duration: Duration::Quarter,
        }));
        assert_eq!(app.entry_error, Some(InsertError::CrossesBarline));
        assert!(!playing_preview(&app));

        app.update(Message::SetEntry(false));
        app.update(Message::SelectEvent(Some(rest)));
        assert!(!playing_preview(&app));
        app.update(Message::SelectEvent(Some(note)));
        assert!(playing_preview(&app));
        let report = app.playback.as_ref().unwrap().report();
        assert_eq!(report.state, TransportState::Stopped);
        assert_eq!(report.frame, 0);
    }

    #[test]
    fn page_preview_reflows_for_paper_and_preserves_editor_state() {
        let mut app = App::default();
        for _ in 3..24 {
            app.update(Message::AddMeasure);
        }
        app.update(Message::SetEntry(true));
        app.update(Message::EnterAtCursor(EventKind::Note(Pitch::E4)));
        let focus = app.focus;
        let revision = app.revision();

        app.update(Message::SetPreview(true));
        assert_eq!(app.preview.as_ref().unwrap().pages.len(), 2);
        app.update(Message::SetPageZoom(Zoom::Double));
        assert_eq!(app.preview.as_ref().unwrap().pages.len(), 2);
        app.update(Message::SetPaper(Paper::A4));
        assert_eq!(app.preview.as_ref().unwrap().pages.len(), 1);
        assert_eq!(app.revision(), revision);
        app.update(Message::SetPreview(false));
        assert!(app.preview.is_none());
        assert!(app.entering);
        assert_eq!(app.focus, focus);
        assert_eq!(app.zoom, Zoom::Normal);
    }

    #[test]
    fn page_click_and_keyboard_edit_the_same_score_and_share_undo() {
        use crate::layout::STAFF_BOTTOM;
        use crate::page::STAFF_SPACE;
        use iced::Point;

        for zoom in [Zoom::Normal, Zoom::Double] {
            let mut app = App::default();
            for _ in 3..24 {
                app.update(Message::AddMeasure);
            }
            app.update(Message::SetPreview(true));
            app.update(Message::SetPageZoom(zoom));
            app.update(Message::SetEntry(true));
            app.update(Message::SetDuration(Duration::Eighth));
            app.update(Message::SetAccidental(Accidental::Flat));

            let preview = app.preview.as_ref().unwrap();
            let page = &preview.pages[1];
            let system = &page.systems[0];
            let position = ScorePosition {
                measure: system.first_measure + 1,
                slot: 6,
            };
            let local = ScorePosition {
                measure: 1,
                ..position
            };
            let scale = zoom.scale();
            let origin = preview
                .cursor_point(position, scale, app.theme.layout.page_gap)
                .unwrap();
            assert!(origin.y > preview.paper.size().height * scale);
            let sheet = PageSheet {
                paper: preview.paper,
                page,
                title: "Notes".into(),
                scale,
                colors: app.theme.paper,
                selection: None,
                playhead: None,
                sounding: Default::default(),
                entry: Some(PageEntry {
                    cursor: app.focus.cursor,
                    duration: app.duration,
                    accidental: app.accidental,
                }),
            };
            let pointer = Point::new(
                (system.x + (system.staff.slot_x(local) + 0.65) * STAFF_SPACE) * scale,
                (system.y + STAFF_BOTTOM * STAFF_SPACE) * scale,
            );
            let message = sheet
                .click_message(pointer)
                .expect("editable system on page two");
            app.update(message);
            app.update(Message::EnterAtCursor(EventKind::Rest));
            let events = &app.score.tracks[0].measures[position.measure].events;
            let [half_rest, quarter_rest, note, final_rest] = events.as_slice() else {
                panic!("expected a filled measure with two preceding rests");
            };
            assert_eq!(
                (half_rest.start_slot, half_rest.duration),
                (0, Duration::Half)
            );
            assert_eq!(
                (quarter_rest.start_slot, quarter_rest.duration),
                (4, Duration::Quarter)
            );
            assert_eq!(note.start_slot, 6);
            assert_eq!(
                note.kind,
                EventKind::Note(Pitch::E4.with_accidental(Accidental::Flat))
            );
            assert_eq!(final_rest.start_slot, 7);
            assert_eq!(final_rest.kind, EventKind::Rest);
            app.update(Message::SetPreview(false));
            app.update(Message::Undo);
            assert_eq!(
                app.score.tracks[0].measures[position.measure].events.len(),
                3
            );
            assert_eq!(app.focus.cursor.unwrap().measure, position.measure);
            assert_eq!(app.focus.cursor.unwrap().slot, 7);
        }
    }

    #[test]
    fn append_at_end_and_undo_restore_the_measure_and_cursor() {
        let mut app = App::default();
        app.update(Message::SetEntry(true));
        app.update(Message::SetDuration(Duration::Whole));
        app.update(Message::EnterAtCursor(EventKind::Rest));
        let at_end = app.focus;
        assert_eq!(at_end.cursor, None);

        app.update(Message::AddMeasure);
        assert_eq!(app.score.tracks[0].measures.len(), 4);
        let appended = app.focus;
        assert_eq!(
            appended.cursor,
            Some(ScorePosition {
                measure: 3,
                slot: 0
            })
        );
        app.update(Message::EnterAtCursor(EventKind::Note(Pitch::E4)));
        let note = app.score.tracks[0].measures[3].events[0];

        app.update(Message::Undo);
        assert!(app.score.tracks[0].measures[3].events.is_empty());
        app.update(Message::Undo);
        assert_eq!(app.score.tracks[0].measures.len(), 3);
        assert_eq!(app.focus, at_end);
        app.update(Message::Redo);
        assert_eq!(app.focus, appended);
        app.update(Message::Redo);
        assert_eq!(app.score.tracks[0].measures[3].events, [note]);
    }

    #[test]
    fn cursor_reveal_scrolls_only_past_viewport_margins() {
        assert_eq!(reveal_offset(300.0, 200.0, 400.0, 12.0), None);
        assert_eq!(reveal_offset(590.0, 200.0, 400.0, 12.0), Some(214.0));
        assert_eq!(reveal_offset(210.0, 200.0, 400.0, 12.0), Some(186.0));
        assert_eq!(reveal_offset(10.0, 200.0, 400.0, 12.0), Some(0.0));
        assert_eq!(reveal_offset(10.0, 0.0, 400.0, 12.0), None);
    }

    #[test]
    fn shortcuts_route_to_entry_and_history_without_interpreting_modified_pitch_keys() {
        let press = |key, modifiers, repeat| {
            let key = keyboard::Key::Character(key);
            key_message(keyboard::Event::KeyPressed {
                modified_key: key.clone(),
                key,
                physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyC),
                location: keyboard::Location::Standard,
                modifiers,
                text: None,
                repeat,
            })
        };
        let plain = keyboard::Modifiers::empty();
        assert!(
            matches!(press("c".into(), plain, false), Some(Message::EnterAtCursor(EventKind::Note(pitch))) if pitch == Pitch::from_key("C").unwrap())
        );
        assert!(matches!(
            press("4".into(), plain, false),
            Some(Message::SetDuration(Duration::Eighth))
        ));
        assert!(matches!(
            press("r".into(), plain, false),
            Some(Message::EnterAtCursor(EventKind::Rest))
        ));
        assert!(matches!(
            press("z".into(), keyboard::Modifiers::CTRL, false),
            Some(Message::Undo)
        ));
        assert!(matches!(
            press(
                "z".into(),
                keyboard::Modifiers::LOGO | keyboard::Modifiers::SHIFT,
                false
            ),
            Some(Message::Redo)
        ));
        assert!(press("c".into(), keyboard::Modifiers::CTRL, false).is_none());
        assert!(press("c".into(), plain, true).is_none());
    }

    #[test]
    fn mixed_note_and_rest_entry_undoes_and_redoes_the_cursor_and_selection() {
        let mut app = App::default();
        let initial = app.focus;
        app.update(Message::EnterAtCursor(EventKind::Rest));
        assert!(app.score.tracks[0].measures[2].events.is_empty());

        app.update(Message::SetEntry(true));
        app.update(Message::SetDuration(Duration::Eighth));
        app.update(Message::EnterAtCursor(EventKind::Note(Pitch::E4)));
        let after_note = app.focus;
        assert_eq!(after_note.cursor.unwrap().slot, 1);

        app.update(Message::InsertEvent(InsertEvent {
            position: after_note.cursor.unwrap(),
            kind: EventKind::Rest,
            duration: Duration::Half,
        }));
        let after_rest = app.focus;
        assert_eq!(after_rest.cursor.unwrap().slot, 5);
        assert_eq!(
            app.score.tracks[0].measures[2].events[1].kind,
            EventKind::Rest
        );
        let rest = app.score.tracks[0].measures[2].events[1];

        app.update(Message::Undo);
        assert_eq!(app.focus, after_note);
        assert_eq!(app.score.tracks[0].measures[2].events.len(), 1);
        app.update(Message::Undo);
        assert_eq!(app.focus, initial);
        assert!(app.score.tracks[0].measures[2].events.is_empty());
        app.update(Message::Redo);
        app.update(Message::Redo);
        assert_eq!(app.focus, after_rest);
        assert_eq!(app.score.tracks[0].measures[2].events[1], rest);
    }

    #[test]
    fn rejected_edit_preserves_redo_and_a_successful_branch_discards_it() {
        let mut app = App::default();
        app.update(Message::SetEntry(true));
        app.update(Message::EnterAtCursor(EventKind::Note(Pitch::E4)));
        app.update(Message::Undo);
        let focus = app.focus;

        app.update(Message::InsertEvent(InsertEvent {
            position: ScorePosition {
                measure: 2,
                slot: 7,
            },
            kind: EventKind::Rest,
            duration: Duration::Quarter,
        }));
        assert_eq!(app.focus, focus);
        assert_eq!(app.entry_error, Some(InsertError::CrossesBarline));
        assert_eq!(app.redo.len(), 1);

        app.update(Message::EnterAtCursor(EventKind::Rest));
        assert_eq!(app.entry_error, None);
        assert!(app.redo.is_empty());
        app.update(Message::Redo);
        assert_eq!(
            app.score.tracks[0].measures[2].events[0].kind,
            EventKind::Rest
        );
    }
}
