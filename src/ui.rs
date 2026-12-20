mod controls;
mod pan_viewport;
pub(crate) mod theme;

use std::fmt;

use iced::widget::{
    Id, button, column, container, mouse_area, pick_list, responsive, row, rule, scrollable, space,
    stack, text, text_input, tooltip,
};
use iced::{Alignment, Element, Length, Size};

use crate::document::{FileAction, FileMessage};
use crate::editor_playback::{OutputMode, PlaybackAction};
use crate::page::{PageEntry, PageLayout, PageSheet, Paper};
use crate::score::{Accidental, Duration, Dynamic, EventKind, Instrument};
use crate::score_scroll::FollowPlayback;
use crate::staff::{Staff, Zoom};
use crate::{App, Message, PAGE_SCROLL, SCORE_SCROLL};
use controls::{action_menu, label, text_button};
use pan_viewport::{DotGrid, PanViewport};
use theme::UiTheme;

pub(crate) const PATH_INPUT: Id = Id::new("score-file-path");
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Control {
    File(FileAction),
    View,
    #[cfg(target_os = "macos")]
    InstrumentEditor,
    Paper(Paper),
    Entry,
    Zoom(Zoom),
    Rest,
    Undo,
    Redo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Menu {
    File,
    Project,
    Playback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuAction {
    File(FileAction),
    AddMeasure,
    AddTrack,
    Playback(PlaybackAction),
    ToggleFollowPlayback,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct MenuItem {
    label: &'static str,
    action: MenuAction,
}

impl MenuAction {
    pub(crate) fn message(self) -> Message {
        match self {
            Self::File(action) => Message::File(FileMessage::Action(action)),
            Self::AddMeasure => Message::AddMeasure,
            Self::AddTrack => Message::AddTrack,
            Self::Playback(action) => Message::Playback(action),
            Self::ToggleFollowPlayback => Message::ToggleFollowPlayback,
        }
    }
}

impl MenuItem {
    const fn file(label: &'static str, action: FileAction) -> Self {
        Self {
            label,
            action: MenuAction::File(action),
        }
    }
}

impl fmt::Display for MenuItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label)
    }
}

fn dropdown<'a>(
    theme: &UiTheme,
    menu: Menu,
    title: &'a str,
    items: Vec<MenuItem>,
) -> Element<'a, Message> {
    action_menu(
        theme,
        title,
        items,
        move |item| Message::SelectMenu(menu, item.action),
        Message::MenuOpened(menu),
        Message::MenuClosed(menu),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TrackChoice(usize);

impl fmt::Display for TrackChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Track {}", self.0 + 1)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct InstrumentChoice(Instrument);

impl fmt::Display for InstrumentChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Instrument::BuiltIn => f.write_str("Built-in"),
            Instrument::Vst3(path) => f.write_str(
                std::path::Path::new(path)
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or("VST3"),
            ),
        }
    }
}

impl App {
    pub(crate) fn view(&self) -> Element<'_, Message> {
        if let Some(dialog) = self.file_dialog() {
            return dialog;
        }

        let workspace = match &self.preview {
            Some(preview) => self.page_view(preview),
            None => self.staff_view(),
        };
        let mut header = column![self.menu_bar()];
        if let Some(feedback) = self.feedback() {
            header = header.push(feedback);
        }
        column![
            header,
            rule::horizontal(self.theme.layout.rule_thickness),
            row![
                self.sidebar(),
                rule::vertical(self.theme.layout.rule_thickness),
                container(workspace)
                    .padding(self.theme.layout.workspace_padding)
                    .width(Length::Fill)
                    .height(Length::Fill),
            ]
            .height(Length::Fill),
        ]
        .height(Length::Fill)
        .into()
    }

    fn feedback(&self) -> Option<Element<'_, Message>> {
        let mut feedback = Vec::new();
        if !self.file_feedback().is_empty() {
            feedback.push(label(&self.theme, self.file_feedback()).into());
        }
        if let Some(message) = &self.playback_feedback {
            feedback.push(label(&self.theme, message.as_str()).into());
        }
        if let Some(playback) = &self.playback {
            feedback.extend(
                playback
                    .instrument_warnings()
                    .iter()
                    .map(|warning| label(&self.theme, warning.as_str()).into()),
            );
        }
        if let Some(error) = self.entry_error {
            feedback.push(label(&self.theme, error.to_string()).into());
        } else if self.entering && self.focus.cursor.is_none() {
            feedback.push(
                label(
                    &self.theme,
                    "End of score. Add a measure or move the cursor left.",
                )
                .into(),
            );
        }
        (!feedback.is_empty()).then(|| {
            container(column(feedback))
                .padding(self.theme.layout.menu_bar_padding)
                .width(Length::Fill)
                .into()
        })
    }

    fn menu_bar(&self) -> Element<'_, Message> {
        let file = vec![
            MenuItem::file("Open", FileAction::Open),
            MenuItem::file("Save", FileAction::Save),
            MenuItem::file("Save as", FileAction::SaveAs),
            MenuItem::file("Export PDF", FileAction::ExportPdf),
            MenuItem::file("Print", FileAction::Print),
        ];
        let mut project = vec![
            MenuItem {
                label: "Add measure",
                action: MenuAction::AddMeasure,
            },
            MenuItem {
                label: "Add track",
                action: MenuAction::AddTrack,
            },
        ];
        if self.document.has_recovery() {
            project.extend([
                MenuItem::file("Discard draft", FileAction::DiscardRecovery),
                MenuItem::file("Recover draft", FileAction::Recover),
            ]);
        }
        let mut menus = row![
            dropdown(&self.theme, Menu::File, "File", file),
            dropdown(&self.theme, Menu::Project, "Project", project),
            self.playback_menu(),
        ]
        .align_y(Alignment::Center)
        .spacing(self.theme.layout.compact_gap);
        if let Some(playback) = &self.playback {
            menus = menus.push(label(&self.theme, playback.status()).size(self.theme.text.small));
        }
        container(menus)
            .padding(self.theme.layout.menu_bar_padding)
            .width(Length::Fill)
            .into()
    }

    fn playback_menu(&self) -> Element<'_, Message> {
        let item = |label, action| MenuItem {
            label,
            action: MenuAction::Playback(action),
        };
        let mut items = vec![
            item("Play", PlaybackAction::Play),
            item("Pause", PlaybackAction::Pause),
            item("Stop", PlaybackAction::Stop),
        ];
        if self.playback_start().is_some() {
            items.push(item(
                "Play from selection",
                PlaybackAction::PlayFromSelection,
            ));
        }
        items.push(MenuItem {
            label: match self.follow_playback {
                FollowPlayback::Off => "Follow playback",
                FollowPlayback::On => "Stop following",
                FollowPlayback::Suspended => "Resume following",
            },
            action: MenuAction::ToggleFollowPlayback,
        });
        #[cfg(target_os = "macos")]
        items.push(match self.playback_output {
            OutputMode::Silent => item(
                "Use speakers",
                PlaybackAction::SetOutput(OutputMode::Speakers),
            ),
            OutputMode::Speakers => item(
                "Use silent preview",
                PlaybackAction::SetOutput(OutputMode::Silent),
            ),
        });
        let title = match self.playback_output {
            OutputMode::Silent => "Silent playback",
            #[cfg(target_os = "macos")]
            OutputMode::Speakers => "Playback",
        };
        dropdown(&self.theme, Menu::Playback, title, items)
    }

    fn sidebar(&self) -> Element<'_, Message> {
        let duration = |symbol, name, duration| {
            self.notation_button(
                symbol,
                name,
                self.entering.then_some(Message::SetDuration(duration)),
                self.entering && self.duration == duration,
            )
        };
        let accidental = |symbol, name, accidental| {
            self.notation_button(
                symbol,
                name,
                self.entering.then_some(Message::SetAccidental(accidental)),
                self.entering && self.accidental == accidental,
            )
        };
        let target = self.dynamic_target();
        let marking = target.and_then(|position| {
            self.score.tracks[self.focus.track].measures[position.measure]
                .dynamics
                .get(&position.slot)
                .copied()
        });
        let dynamics = pick_list(Dynamic::ALL, marking, |dynamic| {
            Message::SetDynamic(Some(dynamic))
        })
        .placeholder("Add marking")
        .font(self.theme.text.font)
        .text_size(self.theme.text.body)
        .style(theme::action_menu)
        .width(Length::Fill);
        let dynamics: Element<'_, Message> = if target.is_some() {
            dynamics.into()
        } else {
            label(&self.theme, "Select a note or move the cursor")
                .size(self.theme.text.small)
                .into()
        };
        let rest = self.control(
            Control::Rest,
            "Insert rest (R)",
            (self.entering && self.focus.cursor.is_some())
                .then_some(Message::EnterAtCursor(EventKind::Rest)),
        );
        let tracks = (0..self.score.tracks.len())
            .map(TrackChoice)
            .collect::<Vec<_>>();
        let instruments = self
            .available_instruments
            .iter()
            .cloned()
            .map(InstrumentChoice)
            .collect::<Vec<_>>();
        let instrument = InstrumentChoice(self.score.tracks[self.focus.track].instrument.clone());
        let instrument_controls = column![
            pick_list(tracks, Some(TrackChoice(self.focus.track)), |track| {
                Message::SetTrack(track.0)
            })
            .width(Length::Fill)
            .font(self.theme.text.font)
            .text_size(self.theme.text.body)
            .style(theme::action_menu),
            label(&self.theme, "Instrument").size(self.theme.text.small),
            pick_list(instruments, Some(instrument), |instrument| {
                Message::SetInstrument(instrument.0)
            })
            .width(Length::Fill)
            .font(self.theme.text.font)
            .text_size(self.theme.text.body)
            .style(theme::action_menu),
        ]
        .spacing(self.theme.layout.sidebar_gap);
        #[cfg(target_os = "macos")]
        let instrument_controls = if matches!(
            self.score.tracks[self.focus.track].instrument,
            Instrument::Vst3(_)
        ) {
            instrument_controls.push(self.control(
                Control::InstrumentEditor,
                "Open plug-in editor",
                Some(Message::OpenInstrumentEditor),
            ))
        } else {
            instrument_controls
        };
        let palette = column![
            instrument_controls,
            self.control(
                Control::Entry,
                if self.entering {
                    "Finish entry"
                } else {
                    "Note entry"
                },
                Some(Message::SetEntry(!self.entering)),
            ),
            label(&self.theme, "Note value").size(self.theme.text.small),
            row![
                duration("\u{E1D2}", "Whole (1)", Duration::Whole),
                duration("\u{E1D3}", "Half (2)", Duration::Half),
                duration("\u{E1D5}", "Quarter (3)", Duration::Quarter),
                duration("\u{E1D7}", "Eighth (4)", Duration::Eighth),
            ]
            .spacing(self.theme.layout.compact_gap),
            rest,
            label(&self.theme, "Accidental").size(self.theme.text.small),
            row![
                accidental("\u{E260}", "Flat (-)", Accidental::Flat),
                accidental("\u{E261}", "Natural (0)", Accidental::Natural),
                accidental("\u{E262}", "Sharp (=)", Accidental::Sharp),
            ]
            .spacing(self.theme.layout.compact_gap),
            label(&self.theme, "Dynamics").size(self.theme.text.small),
            dynamics,
        ]
        .spacing(self.theme.layout.sidebar_gap);
        let palette = if marking.is_some() {
            palette.push(text_button(
                &self.theme,
                "Remove marking",
                false,
                Some(Message::SetDynamic(None)),
            ))
        } else {
            palette
        };
        container(scrollable(palette).height(Length::Fill))
            .width(self.theme.layout.sidebar_width)
            .height(Length::Fill)
            .padding(self.theme.layout.sidebar_padding)
            .into()
    }

    fn notation_button(
        &self,
        symbol: &'static str,
        name: &'static str,
        action: Option<Message>,
        selected: bool,
    ) -> Element<'_, Message> {
        let symbol = text(symbol)
            .font(crate::fonts::LELAND)
            .size(25)
            .center()
            .width(24)
            .height(32);
        tooltip(
            button(symbol)
                .padding(2)
                .on_press_maybe(action)
                .style(move |theme, status| theme::symbol_button(theme, status, selected)),
            container(label(&self.theme, name))
                .padding(5)
                .style(container::rounded_box),
            tooltip::Position::Top,
        )
        .into()
    }

    fn history_controls(&self) -> Element<'_, Message> {
        row![
            self.control(
                Control::Undo,
                "Undo",
                (!self.undo.is_empty()).then_some(Message::Undo)
            ),
            self.control(
                Control::Redo,
                "Redo",
                (!self.redo.is_empty()).then_some(Message::Redo)
            ),
        ]
        .spacing(self.theme.layout.compact_gap)
        .into()
    }

    fn zoom_controls(&self, zoom: Zoom, message: fn(Zoom) -> Message) -> Element<'_, Message> {
        row![
            self.text_control(
                Control::Zoom(Zoom::Normal),
                "100%",
                Some(message(Zoom::Normal)),
                zoom == Zoom::Normal
            ),
            self.text_control(
                Control::Zoom(Zoom::Double),
                "200%",
                Some(message(Zoom::Double)),
                zoom == Zoom::Double
            ),
        ]
        .spacing(self.theme.layout.compact_gap)
        .into()
    }

    fn staff_view(&self) -> Element<'_, Message> {
        let visuals = self
            .playback
            .as_ref()
            .and_then(|playback| playback.visuals(iced::time::Instant::now()));
        let space = self.zoom.staff_space();
        let dimensions = Size::new(self.layout.width() * space, self.layout.height() * space);
        let viewport = self.pan_workspace(SCORE_SCROLL, dimensions, Message::Scrolled, move || {
            Staff {
                layout: &self.layout,
                selection: self.focus.selection,
                zoom: self.zoom,
                entering: self.entering,
                entry_cursor: self.focus.cursor,
                playhead: visuals.map(|visuals| visuals.position),
                sounding: visuals.map(|visuals| visuals.sounding).unwrap_or_default(),
                duration: self.duration,
                accidental: self.accidental,
                colors: self.theme.paper,
            }
            .into()
        });
        column![
            row![
                label(&self.theme, self.document.heading(self.revision()))
                    .size(self.theme.text.heading),
                space::horizontal(),
                self.history_controls(),
                self.control(Control::View, "Page view", Some(Message::SetPreview(true))),
                self.zoom_controls(self.zoom, Message::SetZoom),
            ]
            .spacing(self.theme.layout.control_gap)
            .align_y(Alignment::Center),
            viewport,
        ]
        .spacing(self.theme.layout.section_gap)
        .height(Length::Fill)
        .into()
    }

    fn page_view<'a>(&'a self, preview: &'a PageLayout) -> Element<'a, Message> {
        let paper = |label, paper| {
            self.text_control(
                Control::Paper(paper),
                label,
                Some(Message::SetPaper(paper)),
                preview.paper == paper,
            )
        };
        let title = self.document.print_title();
        let visuals = self
            .playback
            .as_ref()
            .and_then(|playback| playback.visuals(iced::time::Instant::now()));
        let scale = self.page_zoom.scale();
        let paper_size = preview.paper.size();
        let gap = self.theme.layout.page_gap;
        let count = preview.pages.len();
        let dimensions = Size::new(
            paper_size.width * scale,
            paper_size.height * scale * count as f32 + gap * count.saturating_sub(1) as f32,
        );
        let viewport =
            self.pan_workspace(PAGE_SCROLL, dimensions, Message::PageScrolled, move || {
                column(preview.pages.iter().map(|page| {
                    PageSheet {
                        paper: preview.paper,
                        page,
                        title: title.clone(),
                        scale,
                        colors: self.theme.paper,
                        selection: self.focus.selection,
                        playhead: visuals.map(|visuals| visuals.position),
                        sounding: visuals.map(|visuals| visuals.sounding).unwrap_or_default(),
                        entry: self.entering.then_some(PageEntry {
                            cursor: self.focus.cursor,
                            duration: self.duration,
                            accidental: self.accidental,
                        }),
                    }
                    .into()
                }))
                .spacing(gap)
                .into()
            });
        column![
            row![
                label(&self.theme, "Page view").size(self.theme.text.heading),
                space::horizontal(),
                self.history_controls(),
                self.control(
                    Control::View,
                    "Score editor",
                    Some(Message::SetPreview(false))
                ),
                paper("Letter", Paper::Letter),
                paper("A4", Paper::A4),
                self.zoom_controls(self.page_zoom, Message::SetPageZoom),
            ]
            .spacing(self.theme.layout.control_gap)
            .align_y(Alignment::Center),
            viewport,
        ]
        .spacing(self.theme.layout.section_gap)
        .height(Length::Fill)
        .into()
    }

    fn pan_workspace<'a>(
        &self,
        id: Id,
        dimensions: Size,
        on_scroll: fn(scrollable::Viewport) -> Message,
        content: impl Fn() -> Element<'a, Message> + 'a,
    ) -> Element<'a, Message> {
        let margin = self.theme.layout.pan_margin;
        let inset = if id == PAGE_SCROLL {
            self.theme.layout.page_inset
        } else {
            0.0
        };
        let initial_offset = (inset - margin / 2.0).max(0.0);
        responsive(move |available| {
            let size = Size::new(
                (dimensions.width + inset).max(available.width + initial_offset) + margin,
                (dimensions.height + inset).max(available.height + initial_offset) + margin,
            );
            let grid = Element::new(DotGrid(size));
            let canvas = stack![
                grid,
                container(column![content()]).padding(iced::Padding {
                    top: inset,
                    left: inset,
                    ..iced::Padding::ZERO
                })
            ];
            Element::new(PanViewport::new(
                id.clone(),
                initial_offset,
                canvas.into(),
                on_scroll,
            ))
        })
        .into()
    }

    fn control(
        &self,
        control: Control,
        label: &'static str,
        action: Option<Message>,
    ) -> Element<'_, Message> {
        self.text_control(control, label, action, false)
    }

    fn text_control(
        &self,
        control: Control,
        label: &'static str,
        action: Option<Message>,
        selected: bool,
    ) -> Element<'_, Message> {
        let emphasized = selected || (action.is_some() && self.hovered_control == Some(control));
        mouse_area(text_button(&self.theme, label, emphasized, action))
            .on_enter(Message::HoverControl(control, true))
            .on_exit(Message::HoverControl(control, false))
            .into()
    }

    fn file_control(&self, label: &'static str, action: FileAction) -> Element<'_, Message> {
        self.control(
            Control::File(action),
            label,
            Some(Message::File(FileMessage::Action(action))),
        )
    }

    fn file_dialog(&self) -> Option<Element<'_, Message>> {
        let dialog = self.document.dialog()?;
        let opening = dialog.action == FileAction::Open;
        let title = match dialog.action {
            FileAction::Open => "Open score",
            FileAction::ExportPdf => "Export PDF",
            FileAction::Print => "Save PDF for printing",
            _ => "Save score as",
        };
        let submit = match (opening, dialog.confirm) {
            (true, true) => "Discard changes and open",
            (false, true) => "Replace file",
            (true, false) => "Open score",
            (false, false) => match dialog.action {
                FileAction::ExportPdf => "Export PDF",
                FileAction::Print => "Save and open PDF",
                _ => "Save score",
            },
        };
        let hint = if dialog.action.pdf() {
            "Path to a .pdf file"
        } else {
            "Path to a .notation file"
        };
        let mut content = column![
            label(&self.theme, title).size(self.theme.text.dialog_heading),
            label(&self.theme, "File path"),
            text_input(hint, &dialog.input)
                .font(self.theme.text.font)
                .size(self.theme.text.body)
                .id(PATH_INPUT)
                .on_input(|value| Message::File(FileMessage::PathChanged(value)))
                .on_submit(Message::File(FileMessage::Action(FileAction::Confirm))),
            row![
                self.file_control(submit, FileAction::Confirm),
                self.file_control("Cancel", FileAction::Cancel),
            ]
            .spacing(self.theme.layout.section_gap),
        ]
        .spacing(self.theme.layout.control_gap);
        if !self.file_feedback().is_empty() {
            content = content.push(label(&self.theme, self.file_feedback()));
        }
        Some(
            container(content)
                .padding(self.theme.layout.dialog_padding)
                .into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fonts;
    use iced::advanced::layout::{Layout, Limits};
    use iced::advanced::renderer::Headless;
    use iced::advanced::widget::Tree;
    use iced::advanced::{Shell, clipboard};
    use iced::{Color, Event, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector, mouse};

    fn software_renderer() -> Renderer {
        iced::futures::executor::block_on(<Renderer as Headless>::new(
            fonts::ET_BOOK,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer")
    }

    #[test]
    fn scrollable_reports_manual_movement_separately_from_an_app_scroll() {
        use crate::score_scroll::ScoreViewport;
        use iced::advanced::widget::operation::scrollable::scroll_to;

        let renderer = software_renderer();
        let id = Id::new("follow-test");
        let viewport = Rectangle::with_size(Size::new(160.0, 120.0));
        let mut element: Element<'_, scrollable::Viewport> = scrollable(
            space::horizontal()
                .width(Length::Fixed(520.0))
                .height(Length::Fixed(90.0)),
        )
        .id(id.clone())
        .horizontal()
        .width(Length::Fill)
        .on_scroll(|viewport| viewport)
        .into();
        let mut tree = Tree::new(&element);
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &Limits::new(Size::ZERO, viewport.size()),
        );
        let cursor = mouse::Cursor::Available(Point::new(40.0, 30.0));
        let update =
            |element: &mut Element<'_, scrollable::Viewport>, tree: &mut Tree, event: Event| {
                let mut messages = Vec::new();
                element.as_widget_mut().update(
                    tree,
                    &event,
                    Layout::new(&node),
                    cursor,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &viewport,
                );
                assert_eq!(messages.len(), 1);
                messages[0]
            };
        let redraw = || {
            Event::Window(iced::window::Event::RedrawRequested(
                iced::time::Instant::now(),
            ))
        };
        let mut tracking = ScoreViewport::default();
        assert!(!tracking.observe(update(&mut element, &mut tree, redraw()).into()));

        let target = scrollable::AbsoluteOffset {
            x: Some(120.0),
            y: None,
        };
        tracking.expect_scroll(target);
        element.as_widget_mut().operate(
            &mut tree,
            Layout::new(&node),
            &renderer,
            &mut scroll_to::<()>(id, target),
        );
        assert!(!tracking.observe(update(&mut element, &mut tree, redraw()).into()));
        assert_eq!(tracking.geometry().unwrap().offset.x, 120.0);

        let wheel = Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 30.0, y: 0.0 },
        });
        assert!(tracking.observe(update(&mut element, &mut tree, wheel).into()));
        assert_ne!(tracking.geometry().unwrap().offset.x, 120.0);
    }

    #[test]
    fn middle_drag_pans_both_score_views_and_preserves_note_selection() {
        use crate::score_scroll::FollowPlayback;

        let renderer = software_renderer();
        let window = Rectangle::with_size(Size::new(960.0, 420.0));
        for page in [false, true] {
            let mut app = App::default();
            app.update(Message::SetPreview(page));
            app.update(Message::Playback(PlaybackAction::Play));
            app.follow_playback = FollowPlayback::On;

            let (started, selected) = {
                let mut view = app.view();
                let mut tree = Tree::new(&view);
                let node = view.as_widget_mut().layout(
                    &mut tree,
                    &renderer,
                    &Limits::new(Size::ZERO, window.size()),
                );
                let workspace = Layout::new(&node).children().nth(2).unwrap();
                let score = workspace
                    .children()
                    .nth(2)
                    .unwrap()
                    .children()
                    .next()
                    .unwrap();
                let children = score.children().collect::<Vec<_>>();
                let [_, viewport] = children.as_slice() else {
                    panic!("expected the score toolbar and viewport");
                };
                let bounds = viewport.bounds();
                assert_eq!(
                    bounds.y + bounds.height,
                    window.height - app.theme.layout.workspace_padding.bottom
                );

                let mut dispatch = |event: Event, position| {
                    let mut messages = Vec::new();
                    let mut shell = Shell::new(&mut messages);
                    view.as_widget_mut().update(
                        &mut tree,
                        &event,
                        Layout::new(&node),
                        mouse::Cursor::Available(position),
                        &renderer,
                        &mut clipboard::Null,
                        &mut shell,
                        &window,
                    );
                    (shell.is_event_captured(), messages)
                };

                let origin = Point::new(bounds.x + 30.0, bounds.y + bounds.height - 25.0);
                let redraw = || {
                    Event::Window(iced::window::Event::RedrawRequested(
                        iced::time::Instant::now(),
                    ))
                };
                dispatch(redraw(), origin);
                let (captured, started) = dispatch(
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Middle)),
                    origin,
                );
                assert!(captured);
                assert!(matches!(started.as_slice(), [Message::PanStarted]));

                let initial = if page {
                    app.theme.layout.page_inset - app.theme.layout.pan_margin / 2.0
                } else {
                    0.0
                };
                if page {
                    let down_right = origin + Vector::new(34.0, 24.0);
                    dispatch(
                        Event::Mouse(mouse::Event::CursorMoved {
                            position: down_right,
                        }),
                        down_right,
                    );
                    let (_, report) = dispatch(redraw(), down_right);
                    assert!(report.iter().any(|message| matches!(message,
                            Message::PageScrolled(viewport) if viewport.absolute_offset().x == initial - 34.0
                                && viewport.absolute_offset().y == initial - 24.0
                        )));
                }

                // Continue the gesture outside the score viewport and release there.
                let end = origin - Vector::new(52.0, 31.0);
                let (captured, moved) = dispatch(
                    Event::Mouse(mouse::Event::CursorMoved { position: end }),
                    end,
                );
                assert!(captured);
                assert!(moved.is_empty());
                let (_, report) = dispatch(redraw(), end);
                assert!(
                    report.iter().any(|message| match message {
                        Message::Scrolled(viewport) if !page =>
                            viewport.absolute_offset().x == 52.0
                                && viewport.absolute_offset().y == 31.0,
                        Message::PageScrolled(viewport) if page =>
                            viewport.absolute_offset().x == initial + 52.0
                                && viewport.absolute_offset().y == initial + 31.0,
                        _ => false,
                    })
                );

                let (captured, _) = dispatch(
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Middle)),
                    end,
                );
                assert!(captured);
                let note = if let Some(preview) = &app.preview {
                    let system = &preview.pages[0].systems[0];
                    let event = &system.staff.events[0];
                    Point::new(
                        system.x + (event.x + 0.5) * crate::page::STAFF_SPACE,
                        system.y + event.y * crate::page::STAFF_SPACE,
                    )
                } else {
                    // Use a later note so the hit lies inside the viewport after panning.
                    let event = &app.layout.events[1];
                    let space = app.zoom.staff_space();
                    Point::new((event.x + 0.5) * space, event.y * space)
                };
                let inset = if page {
                    app.theme.layout.pan_margin / 2.0
                } else {
                    0.0
                };
                let note = note + Vector::new(bounds.x + inset - 52.0, bounds.y + inset - 31.0);
                let (_, selected) = dispatch(
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    note,
                );
                (started.into_iter().next().unwrap(), selected)
            };
            app.update(started);
            assert_eq!(app.follow_playback, FollowPlayback::Suspended);
            let expected = app.score.tracks[0].measures[0].events[usize::from(!page)].id;
            assert!(selected.iter().any(
                |message| matches!(message, Message::SelectEvent(Some(id)) if *id == expected)
            ));
        }
    }

    #[test]
    fn dropdown_items_route_to_their_actions() {
        let renderer = software_renderer();
        let viewport = Rectangle::with_size(Size::new(360.0, 240.0));
        for (menu, label, item) in [
            (Menu::File, "File", MenuItem::file("Open", FileAction::Open)),
            (
                Menu::Project,
                "Project",
                MenuItem {
                    label: "Add measure",
                    action: MenuAction::AddMeasure,
                },
            ),
            (
                Menu::Playback,
                "Silent playback",
                MenuItem {
                    label: "Play",
                    action: MenuAction::Playback(PlaybackAction::Play),
                },
            ),
        ] {
            let theme = UiTheme::default();
            let mut trigger = dropdown(&theme, menu, label, vec![item]);
            let mut tree = Tree::new(&trigger);
            let node = trigger.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &Limits::new(Size::ZERO, viewport.size()),
            );
            let bounds = Layout::new(&node);
            let mut messages = Vec::new();
            trigger.as_widget_mut().update(
                &mut tree,
                &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                bounds,
                mouse::Cursor::Available(Point::new(8.0, 8.0)),
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &viewport,
            );
            assert!(
                matches!(messages.as_slice(), [Message::MenuOpened(opened)] if *opened == menu)
            );
            {
                let mut overlay = trigger
                    .as_widget_mut()
                    .overlay(&mut tree, bounds, &renderer, &viewport, Vector::ZERO)
                    .expect("open dropdown");
                let overlay = overlay.as_overlay_mut();
                let overlay_node = overlay.layout(&renderer, viewport.size());
                let target = overlay_node.bounds().center();
                let cursor = mouse::Cursor::Available(target);
                for event in [
                    mouse::Event::CursorMoved { position: target },
                    mouse::Event::ButtonPressed(mouse::Button::Left),
                ] {
                    overlay.update(
                        &Event::Mouse(event),
                        Layout::new(&overlay_node),
                        cursor,
                        &renderer,
                        &mut clipboard::Null,
                        &mut Shell::new(&mut messages),
                    );
                }
            }
            let mut app = App::default();
            for message in messages {
                app.update(message);
            }
            match menu {
                Menu::File => assert!(app.document.dialog_open()),
                Menu::Project => assert_eq!(app.score.tracks[0].measures.len(), 4),
                Menu::Playback => assert!(app.playback.as_ref().unwrap().is_active()),
            }
        }
    }

    #[test]
    fn sidebar_is_left_of_the_score_below_the_menu_in_both_views() {
        let mut app = App::default();
        let renderer = software_renderer();
        for (pages, sidebar_width) in [(false, 168.0), (true, 200.0)] {
            app.theme.layout.sidebar_width = sidebar_width;
            app.update(Message::SetPreview(pages));
            let mut view = app.view();
            let mut tree = Tree::new(&view);
            let node = view.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &Limits::new(Size::ZERO, Size::new(960.0, 420.0)),
            );
            let [menu, separator, workspace] = node.children() else {
                panic!("menu and workspace");
            };
            assert!(menu.bounds().height < 40.0);
            assert!(menu.bounds().y < separator.bounds().y);
            assert!(menu.bounds().y < workspace.bounds().y);
            let [sidebar, divider, score] = workspace.children() else {
                panic!("sidebar and score");
            };
            assert_eq!(sidebar.bounds().width, sidebar_width);
            assert_eq!(divider.bounds().x, sidebar.bounds().width);
            assert!(score.bounds().x > sidebar.bounds().x);
            assert!(score.bounds().width > sidebar.bounds().width);
        }
    }

    #[test]
    fn reusable_control_uses_live_theme_typography() {
        let renderer = software_renderer();
        let bounds = Limits::new(Size::ZERO, Size::new(360.0, 240.0));
        let measure = |theme: &UiTheme| {
            let mut button: Element<'_, u8> = text_button(theme, "Apply", false, Some(1)).into();
            let mut tree = Tree::new(&button);
            button
                .as_widget_mut()
                .layout(&mut tree, &renderer, &bounds)
                .size()
        };
        let mut theme = UiTheme::default();
        let regular = measure(&theme);
        theme.text.body = 24.0;
        let larger = measure(&theme);
        assert!(larger.width > regular.width);
        assert!(larger.height > regular.height);
        assert_eq!(
            theme::text_button(&Theme::Dark, iced::widget::button::Status::Hovered).text_color,
            Theme::Dark.extended_palette().background.base.text,
        );
    }

    #[test]
    fn project_action_requires_the_menu_to_be_open() {
        let mut app = App::default();
        let count = app.score.tracks[0].measures.len();
        app.update(Message::SelectMenu(Menu::Project, MenuAction::AddMeasure));
        assert_eq!(app.score.tracks[0].measures.len(), count);
        app.update(Message::MenuOpened(Menu::Project));
        app.update(Message::SelectMenu(Menu::Project, MenuAction::AddMeasure));
        assert_eq!(app.score.tracks[0].measures.len(), count + 1);
        assert!(app.open_menu.is_none());
    }

    #[test]
    fn underlined_control_gets_heavier_without_changing_size_on_hover() {
        use iced::advanced::{graphics, renderer::Style};
        use iced::window;

        let fonts = [fonts::ET_BOOK_ROMAN, fonts::ET_BOOK_BOLD];
        for font in fonts {
            graphics::text::font_system()
                .write()
                .unwrap()
                .load_font(font.into());
        }

        let render_control = |app: &App, cursor, messages: &mut Vec<Message>| {
            let mut renderer = software_renderer();
            let mut control =
                app.control(Control::Entry, "Note entry", Some(Message::SetEntry(true)));
            let mut tree = Tree::new(&control);
            let viewport = Rectangle::with_size(Size::new(140.0, 40.0));
            let node = control.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &Limits::new(Size::ZERO, viewport.size()),
            );
            let layout = Layout::new(&node);
            control.as_widget_mut().update(
                &mut tree,
                &Event::Window(window::Event::RedrawRequested(iced::time::Instant::now())),
                layout,
                cursor,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(messages),
                &viewport,
            );
            control.as_widget().draw(
                &tree,
                &mut renderer,
                &Theme::Light,
                &Style::default(),
                layout,
                cursor,
                &viewport,
            );
            let rgba = renderer.screenshot(Size::new(280, 80), 2.0, Color::WHITE);
            assert_eq!(
                &rgba[..4],
                &[255; 4],
                "button corner should remain unfilled"
            );
            let ink = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| pixel[0] < 128)
                .count();
            (node.size(), ink)
        };

        let mut app = App::default();
        let cursor = mouse::Cursor::Available(Point::new(8.0, 8.0));
        let mut messages = Vec::new();
        let (normal_size, normal_ink) = render_control(&app, cursor, &mut messages);
        assert!(normal_ink > 0);
        assert!(
            messages
                .iter()
                .any(|message| matches!(message, Message::HoverControl(Control::Entry, true)))
        );
        for message in messages.drain(..) {
            app.update(message);
        }
        let (hover_size, hover_ink) = render_control(&app, cursor, &mut messages);
        assert_eq!(normal_size, hover_size);
        assert!(
            hover_ink > normal_ink,
            "bold letters should contain more ink"
        );
    }
}
