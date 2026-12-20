use iced::font::Weight;
use iced::widget::{button, pick_list};
use iced::{Border, Color, Font, Padding, Theme};

use crate::fonts;

#[derive(Clone, Default)]
pub(crate) struct UiTheme {
    // None delegates the window palette to Iced's system appearance.
    pub window: Option<Theme>,
    pub text: Typography,
    pub layout: Metrics,
    pub controls: ControlStyle,
    pub paper: PaperStyle,
}

#[derive(Clone, Copy)]
pub(crate) struct Typography {
    pub font: Font,
    pub emphasis_weight: Weight,
    pub body: f32,
    pub small: f32,
    pub heading: f32,
    pub dialog_heading: f32,
}

impl Typography {
    pub fn emphasized(self) -> Font {
        Font {
            weight: self.emphasis_weight,
            ..self.font
        }
    }
}

impl Default for Typography {
    fn default() -> Self {
        Self {
            font: fonts::ET_BOOK,
            emphasis_weight: Weight::Bold,
            body: 16.0,
            small: 15.0,
            heading: 25.0,
            dialog_heading: 30.0,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Metrics {
    pub sidebar_width: f32,
    pub sidebar_padding: Padding,
    pub sidebar_gap: f32,
    pub menu_bar_padding: Padding,
    pub compact_gap: f32,
    pub control_gap: f32,
    pub section_gap: f32,
    pub pan_margin: f32,
    pub page_inset: f32,
    pub workspace_padding: Padding,
    pub dialog_padding: Padding,
    pub rule_thickness: f32,
    pub page_gap: f32,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            sidebar_width: 168.0,
            sidebar_padding: [10.0, 12.0].into(),
            sidebar_gap: 3.0,
            menu_bar_padding: [2.0, 10.0].into(),
            compact_gap: 4.0,
            control_gap: 8.0,
            section_gap: 12.0,
            pan_margin: 96.0,
            page_inset: 384.0,
            workspace_padding: Padding::new(16.0),
            dialog_padding: Padding::new(24.0),
            rule_thickness: 1.0,
            page_gap: 16.0,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ControlStyle {
    pub button_padding: Padding,
    pub menu_padding: Padding,
    pub underline: bool,
}

impl Default for ControlStyle {
    fn default() -> Self {
        Self {
            button_padding: [3.0, 5.0].into(),
            menu_padding: [4.0, 8.0].into(),
            underline: true,
        }
    }
}

pub(crate) fn window_style(theme: &Theme) -> iced::theme::Style {
    let palette = theme.extended_palette();
    iced::theme::Style {
        background_color: if palette.is_dark {
            Color::from_rgb8(0x0D, 0x0B, 0x0B)
        } else {
            Color::from_rgb8(0xFA, 0xF4, 0xED)
        },
        text_color: palette.background.base.text,
    }
}

pub(crate) fn symbol_button(
    theme: &Theme,
    status: button::Status,
    selected: bool,
) -> button::Style {
    let mut style = button::text(theme, status);
    let palette = theme.extended_palette();
    if selected || status == button::Status::Hovered || status == button::Status::Pressed {
        style.background = Some(palette.primary.weak.color.into());
        style.text_color = palette.primary.weak.text;
        style.border.radius = 4.0.into();
    }
    style
}

pub(crate) fn text_button(theme: &Theme, status: button::Status) -> button::Style {
    let status = match status {
        button::Status::Hovered => button::Status::Active,
        status => status,
    };
    button::text(theme, status)
}

pub(crate) fn action_menu(theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let palette = theme.extended_palette();
    let color = match status {
        pick_list::Status::Active => palette.background.base.text,
        _ => palette.primary.base.color,
    };
    pick_list::Style {
        text_color: color,
        placeholder_color: color,
        handle_color: color,
        background: Color::TRANSPARENT.into(),
        border: Border::default(),
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PaperStyle {
    pub background: Color,
    pub ink: Color,
    pub selection: Color,
    pub playhead: Color,
    pub sounding: Color,
    pub border: Border,
    pub label: Color,
}

impl Default for PaperStyle {
    fn default() -> Self {
        Self {
            background: Color::WHITE,
            ink: Color::from_rgb(0.13, 0.16, 0.19),
            selection: Color::from_rgb(0.07, 0.33, 0.54),
            playhead: Color::from_rgba(0.80, 0.28, 0.08, 0.72),
            sounding: Color::from_rgb(0.76, 0.22, 0.06),
            border: Border {
                color: Color::from_rgb8(210, 210, 210),
                width: 1.0,
                ..Border::default()
            },
            label: Color::BLACK,
        }
    }
}
