//! Middle-button panning over the score's two-axis scrollable.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::widget::operation::{
    Operation,
    scrollable::{scroll_by, scroll_to},
};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::widget::{Id, Scrollable, scrollable};
use iced::{Color, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, mouse, window};

use crate::Message;

pub(super) struct PanViewport<'a> {
    id: Id,
    scrollable: Scrollable<'a, Message>,
    initial_offset: f32,
}

#[derive(Default)]
struct PanState {
    id: Option<Id>,
    grab: Option<Point>,
}

impl<'a> PanViewport<'a> {
    pub fn new(
        id: Id,
        initial_offset: f32,
        content: Element<'a, Message>,
        on_scroll: fn(scrollable::Viewport) -> Message,
    ) -> Self {
        Self {
            scrollable: scrollable(content)
                .id(id.clone())
                .on_scroll(on_scroll)
                .direction(scrollable::Direction::Both {
                    horizontal: scrollable::Scrollbar::default(),
                    vertical: scrollable::Scrollbar::default(),
                })
                .width(Length::Fill)
                .height(Length::Fill),
            id,
            initial_offset,
        }
    }
}

impl Widget<Message, Theme, Renderer> for PanViewport<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<PanState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(PanState::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(
            &self.scrollable as &dyn Widget<Message, Theme, Renderer>,
        )]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.children[0].diff(&self.scrollable as &dyn Widget<Message, Theme, Renderer>);
    }

    fn size(&self) -> Size<Length> {
        self.scrollable.size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = self
            .scrollable
            .layout(&mut tree.children[0], renderer, limits);
        let state = tree.state.downcast_mut::<PanState>();
        if state.id.as_ref() != Some(&self.id) {
            state.id = Some(self.id.clone());
            state.grab = None;
            self.scrollable.operate(
                &mut tree.children[0],
                Layout::new(&node),
                renderer,
                &mut scroll_to(
                    self.id.clone(),
                    scrollable::AbsoluteOffset {
                        x: Some(self.initial_offset),
                        y: Some(self.initial_offset),
                    },
                ),
            );
        }
        node
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.scrollable
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let grab = &mut tree.state.downcast_mut::<PanState>().grab;
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Middle)) => {
                if let Some(position) = cursor.position_over(layout.bounds())
                    && viewport.contains(position)
                {
                    *grab = Some(position);
                    shell.publish(Message::PanStarted);
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) if grab.is_some() => {
                let previous = grab.replace(*position).expect("pointer was grabbed");
                let delta = previous - *position;
                self.scrollable.operate(
                    &mut tree.children[0],
                    layout,
                    renderer,
                    &mut scroll_by(
                        self.id.clone(),
                        scrollable::AbsoluteOffset {
                            x: delta.x,
                            y: delta.y,
                        },
                    ),
                );
                shell.capture_event();
                shell.request_redraw();
                return;
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Middle)) if grab.is_some() => {
                *grab = None;
                shell.capture_event();
                shell.request_redraw();
                return;
            }
            Event::Mouse(mouse::Event::CursorLeft) | Event::Window(window::Event::Unfocused) => {
                if grab.take().is_some() {
                    shell.request_redraw();
                }
            }
            Event::Mouse(_) if grab.is_some() => {
                shell.capture_event();
                return;
            }
            _ => {}
        }
        self.scrollable.update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.scrollable.draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if tree.state.downcast_ref::<PanState>().grab.is_some() {
            mouse::Interaction::Grabbing
        } else {
            self.scrollable
                .mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
        }
    }
}

/// Draw only the portion of the canvas visible through the scrollable.
pub(super) struct DotGrid(pub Size);

impl Widget<Message, Theme, Renderer> for DotGrid {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.0.width), Length::Fixed(self.0.height))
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
        const SPACING: f32 = 20.0;
        const RADIUS: f32 = 1.0;
        let bounds = layout.bounds();
        let Some(visible) = bounds.intersection(viewport) else {
            return;
        };
        let start_x = bounds.x + SPACING * ((visible.x - bounds.x) / SPACING).ceil();
        let mut y = bounds.y + SPACING * ((visible.y - bounds.y) / SPACING).ceil();
        let color = Color {
            a: if theme.extended_palette().is_dark {
                0.22
            } else {
                0.17
            },
            ..theme.extended_palette().background.base.text
        };
        while y < visible.y + visible.height {
            let mut x = start_x;
            while x < visible.x + visible.width {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(
                            Point::new(x - RADIUS, y - RADIUS),
                            Size::new(2.0, 2.0),
                        ),
                        border: iced::Border {
                            radius: RADIUS.into(),
                            ..iced::Border::default()
                        },
                        ..renderer::Quad::default()
                    },
                    color,
                );
                x += SPACING;
            }
            y += SPACING;
        }
    }
}
