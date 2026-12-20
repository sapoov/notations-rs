use iced::Font;

pub const ET_BOOK: Font = Font::with_name("ETBembo");
pub const LELAND: Font = Font::with_name("Leland");

pub const ET_BOOK_ROMAN: &[u8] =
    include_bytes!("../assets/fonts/et-book/et-book-roman-line-figures.ttf");
pub const ET_BOOK_BOLD: &[u8] =
    include_bytes!("../assets/fonts/et-book/et-book-bold-line-figures.ttf");
pub const LELAND_MUSIC: &[u8] = include_bytes!("../assets/fonts/leland/Leland.otf");
pub const LELAND_TEXT: &[u8] = include_bytes!("../assets/fonts/leland/LelandText.otf");

pub const BUNDLED: [&[u8]; 4] = [ET_BOOK_ROMAN, ET_BOOK_BOLD, LELAND_MUSIC, LELAND_TEXT];
