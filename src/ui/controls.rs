use iced::advanced::text::IntoFragment;
use iced::widget::{Button, Text, button, pick_list, rich_text, span, stack, text};
use iced::{Color, Element, Font};

use super::theme::{self, UiTheme};

pub(super) fn label<'a>(theme: &UiTheme, value: impl IntoFragment<'a>) -> Text<'a> {
    text(value).font(theme.text.font).size(theme.text.body)
}

pub(super) fn text_button<'a, Message: Clone + 'a>(
    theme: &UiTheme,
    value: &'a str,
    emphasized: bool,
    action: Option<Message>,
) -> Button<'a, Message> {
    let bold = theme.text.emphasized();
    let font = if emphasized { bold } else { theme.text.font };
    // Reserve the emphasized width so neighboring controls stay put on hover.
    let label = stack![
        label(theme, value).font(bold).color(Color::TRANSPARENT),
        rich_text([span::<(), Font>(value)
            .font(font)
            .underline(theme.controls.underline)])
        .size(theme.text.body),
    ];
    button(label)
        .on_press_maybe(action)
        .padding(theme.controls.button_padding)
        .style(theme::text_button)
}

pub(super) fn action_menu<'a, Item, Message>(
    theme: &UiTheme,
    title: &'a str,
    items: Vec<Item>,
    on_select: impl Fn(Item) -> Message + 'a,
    on_open: Message,
    on_close: Message,
) -> Element<'a, Message>
where
    Item: Clone + PartialEq + ToString + 'a,
    Message: Clone + 'a,
{
    pick_list(items, None::<Item>, on_select)
        .placeholder(title)
        .on_open(on_open)
        .on_close(on_close)
        .font(theme.text.font)
        .text_size(theme.text.small)
        .padding(theme.controls.menu_padding)
        .style(theme::action_menu)
        .into()
}
