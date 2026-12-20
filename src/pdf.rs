use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::Path;

use ttf_parser::{Face, GlyphId, OutlineBuilder};

use crate::engraving::{BEAM_HALF_THICKNESS, Ink, StaffTarget, draw_staff};
use crate::fonts;
use crate::layout::Beam;
use crate::page::{PAGE_MARGIN, PageLabel, PageLayout, STAFF_SPACE, ScorePage};
use crate::project;

pub fn save(path: &Path, layout: &PageLayout, title: &str, replace: bool) -> io::Result<()> {
    project::atomic_write(path, replace, |file| write_pdf(file, layout, title))
}

fn write_pdf(mut output: impl Write, layout: &PageLayout, title: &str) -> io::Result<()> {
    let music = font(fonts::LELAND_MUSIC)?;
    let text = font(fonts::ET_BOOK_ROMAN)?;
    let mut pdf = PdfObjects::new();

    pdf.object(b"<< /Type /Catalog /Pages 2 0 R >>")?;
    let mut children = String::new();
    for index in 0..layout.pages.len() {
        write!(children, "{} 0 R ", 3 + 2 * index).expect("format PDF page reference");
    }
    pdf.object(
        format!(
            "<< /Type /Pages /Count {} /Kids [{children}] >>",
            layout.pages.len(),
        )
        .as_bytes(),
    )?;

    let size = layout.paper.size();
    for (index, page) in layout.pages.iter().enumerate() {
        let content_id = 4 + index * 2;
        pdf.object(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.3} {:.3}] /Resources << >> /Contents {content_id} 0 R >>",
            size.width, size.height
        ).as_bytes())?;
        let commands = page_commands(page, title, size, &music, &text);
        let mut stream = Vec::new();
        writeln!(stream, "<< /Length {} >>\nstream", commands.len())?;
        stream.extend_from_slice(commands.as_bytes());
        stream.extend_from_slice(b"\nendstream");
        pdf.object(&stream)?;
    }
    pdf.finish(&mut output)
}

fn font(bytes: &[u8]) -> io::Result<Face<'_>> {
    Face::parse(bytes, 0).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

struct PdfObjects {
    bytes: Vec<u8>,
    offsets: Vec<usize>,
}

impl PdfObjects {
    fn new() -> Self {
        Self {
            bytes: b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec(),
            offsets: Vec::new(),
        }
    }

    fn object(&mut self, body: &[u8]) -> io::Result<()> {
        self.offsets.push(self.bytes.len());
        writeln!(self.bytes, "{} 0 obj", self.offsets.len())?;
        self.bytes.extend_from_slice(body);
        self.bytes.extend_from_slice(b"\nendobj\n");
        Ok(())
    }

    fn finish(mut self, mut output: impl Write) -> io::Result<()> {
        let start = self.bytes.len();
        let count = self.offsets.len() + 1;
        writeln!(self.bytes, "xref\n0 {count}\n0000000000 65535 f ")?;
        for offset in self.offsets {
            writeln!(self.bytes, "{offset:010} 00000 n ")?;
        }
        writeln!(
            self.bytes,
            "trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF"
        )?;
        output.write_all(&self.bytes)
    }
}

fn page_commands(
    page: &ScorePage,
    title: &str,
    size: iced::Size,
    music: &Face<'_>,
    text: &Face<'_>,
) -> String {
    let mut commands = String::new();
    // Keep the layout's top-left origin and clip to its printable bounds.
    writeln!(commands, "q\n1 0 0 -1 0 {:.3} cm\n0 g", size.height).expect("format PDF transform");
    writeln!(
        commands,
        "{PAGE_MARGIN:.3} {PAGE_MARGIN:.3} {:.3} {:.3} re W n",
        size.width - PAGE_MARGIN * 2.0,
        size.height - PAGE_MARGIN * 2.0
    )
    .expect("format PDF page clip");
    for system in &page.systems {
        draw_staff(
            &mut PdfStaff {
                commands: &mut commands,
                face: music,
                origin: (system.x, system.y),
            },
            &system.staff,
            None,
            None,
        );
    }
    for label in page.labels(title, size.width) {
        draw_label(&mut commands, text, label);
    }
    commands.push('Q');
    commands
}

struct PdfStaff<'a, 'font> {
    commands: &'a mut String,
    face: &'a Face<'font>,
    origin: (f32, f32),
}

impl PdfStaff<'_, '_> {
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.origin.0 + x * STAFF_SPACE,
            self.origin.1 + y * STAFF_SPACE,
        )
    }
}

impl StaffTarget for PdfStaff<'_, '_> {
    fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, _: Ink) {
        let (x, y) = self.point(x, y);
        writeln!(
            self.commands,
            "{x:.3} {y:.3} {:.3} {:.3} re f",
            width * STAFF_SPACE,
            height * STAFF_SPACE
        )
        .expect("format PDF rectangle");
    }

    fn sized_glyph(&mut self, glyph: char, x: f32, baseline: f32, em_spaces: f32, _: Ink) {
        let origin = self.point(x, baseline);
        let id = self.face.glyph_index(glyph).unwrap_or(GlyphId(0));
        draw_glyph(
            self.commands,
            self.face,
            id,
            origin,
            STAFF_SPACE * em_spaces,
        );
    }

    fn beam(&mut self, beam: Beam) {
        let right = beam.x + beam.width;
        for (command, x, y) in [
            ('m', beam.x, beam.left_y - BEAM_HALF_THICKNESS),
            ('l', right, beam.right_y - BEAM_HALF_THICKNESS),
            ('l', right, beam.right_y + BEAM_HALF_THICKNESS),
            ('l', beam.x, beam.left_y + BEAM_HALF_THICKNESS),
        ] {
            let (x, y) = self.point(x, y);
            writeln!(self.commands, "{x:.3} {y:.3} {command}").expect("format PDF beam");
        }
        self.commands.push_str("h f\n");
    }
}

fn draw_label(commands: &mut String, face: &Face<'_>, label: PageLabel<'_>) {
    let scale = label.size / f32::from(face.units_per_em());
    let baseline = label.position.y
        + (1.2 * label.size - f32::from(face.height()) * scale) / 2.0
        + f32::from(face.ascender()) * scale;
    let glyphs = label
        .content
        .chars()
        .map(|c| face.glyph_index(c).unwrap_or(GlyphId(0)));
    let advance = |id| f32::from(face.glyph_hor_advance(id).unwrap_or(0)) * scale;
    let mut x = label.position.x;
    if label.centered {
        x -= glyphs.clone().map(advance).sum::<f32>() / 2.0;
    }
    for id in glyphs {
        draw_glyph(commands, face, id, (x, baseline), label.size);
        x += advance(id);
    }
}

fn draw_glyph(commands: &mut String, face: &Face<'_>, id: GlyphId, origin: (f32, f32), em: f32) {
    let start = commands.len();
    let mut outline = PdfOutline {
        commands,
        origin,
        scale: em / f32::from(face.units_per_em()),
        current: (0.0, 0.0),
        first: (0.0, 0.0),
    };
    if face.outline_glyph(id, &mut outline).is_some() {
        outline.commands.push_str("f\n");
    } else {
        outline.commands.truncate(start);
    }
}

struct PdfOutline<'a> {
    commands: &'a mut String,
    origin: (f32, f32),
    scale: f32,
    current: (f32, f32),
    first: (f32, f32),
}

impl PdfOutline<'_> {
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.origin.0 + x * self.scale,
            self.origin.1 - y * self.scale,
        )
    }
}

impl OutlineBuilder for PdfOutline<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.current = (x, y);
        self.first = self.current;
        let (x, y) = self.point(x, y);
        writeln!(self.commands, "{x:.3} {y:.3} m").expect("format PDF glyph move");
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.current = (x, y);
        let (x, y) = self.point(x, y);
        writeln!(self.commands, "{x:.3} {y:.3} l").expect("format PDF glyph line");
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (from_x, from_y) = self.current;
        self.curve_to(
            from_x + 2.0 / 3.0 * (x1 - from_x),
            from_y + 2.0 / 3.0 * (y1 - from_y),
            x + 2.0 / 3.0 * (x1 - x),
            y + 2.0 / 3.0 * (y1 - y),
            x,
            y,
        );
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.current = (x, y);
        let (x1, y1) = self.point(x1, y1);
        let (x2, y2) = self.point(x2, y2);
        let (x, y) = self.point(x, y);
        writeln!(
            self.commands,
            "{x1:.3} {y1:.3} {x2:.3} {y2:.3} {x:.3} {y:.3} c"
        )
        .expect("format PDF glyph curve");
    }

    fn close(&mut self) {
        self.commands.push_str("h\n");
        self.current = self.first;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::{InsertEvent, ScorePosition};
    use crate::page::Paper;
    use crate::project::TestDirectory;
    use crate::score::{Duration, EventKind, Measure, Pitch, Score};

    fn score_with_beams() -> Score {
        let mut score = Score::example();
        score.tracks[0].measures.resize_with(24, Measure::default);
        for measure in [2, 21] {
            for (slot, letter) in ["C", "D"].into_iter().enumerate() {
                InsertEvent {
                    position: ScorePosition {
                        measure,
                        slot: slot as u8,
                    },
                    kind: EventKind::Note(Pitch::from_key(letter).unwrap()),
                    duration: Duration::Eighth,
                }
                .apply(&mut score)
                .unwrap();
            }
        }
        score
    }

    #[test]
    fn vector_pdf_offsets_pages_and_beam_match_the_layout() {
        let layout = PageLayout::new(&score_with_beams(), Paper::Letter);
        let mut bytes = Vec::new();
        write_pdf(&mut bytes, &layout, "Etude").unwrap();
        let pdf = std::str::from_utf8(&bytes[15..]).unwrap();
        assert_eq!(pdf.matches("/MediaBox [0 0 612.000 792.000]").count(), 2);
        assert!(pdf.contains("/Count 2 /Kids [3 0 R 5 0 R "));
        assert!(!pdf.contains("/Subtype /Image"));
        assert!(pdf.contains(" c\n"), "music and text use glyph outlines");

        let xref: usize = pdf
            .rsplit_once("startxref\n")
            .unwrap()
            .1
            .lines()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let mut table = std::str::from_utf8(&bytes[xref..]).unwrap().lines();
        assert_eq!(table.next(), Some("xref"));
        assert_eq!(table.next(), Some("0 7"));
        table.next();
        for (index, row) in table.take(6).enumerate() {
            let offset: usize = row.split_whitespace().next().unwrap().parse().unwrap();
            assert!(bytes[offset..].starts_with(format!("{} 0 obj", index + 1).as_bytes()));
        }

        let system = &layout.pages[0].systems[0];
        let beam = system.staff.beams[0];
        let left = format!(
            "{:.3} {:.3} m\n",
            system.x + beam.x * STAFF_SPACE,
            system.y + (beam.left_y - BEAM_HALF_THICKNESS) * STAFF_SPACE
        );
        let right = format!(
            "{:.3} {:.3} l\n",
            system.x + (beam.x + beam.width) * STAFF_SPACE,
            system.y + (beam.right_y - BEAM_HALF_THICKNESS) * STAFF_SPACE
        );
        assert!(
            pdf.contains(&(left + &right)),
            "beam must be a sloped vector path"
        );
    }

    #[test]
    #[ignore = "requires mutool on PATH"]
    fn mupdf_rasterizes_exported_letter_and_a4_pages() {
        let directory = TestDirectory::new();
        for (paper, tag, expected_count, width, height) in [
            (Paper::Letter, "letter", 2, 612, 792),
            (Paper::A4, "a4", 1, 596, 842),
        ] {
            let mut score = score_with_beams();
            InsertEvent {
                position: ScorePosition {
                    measure: 0,
                    slot: 0,
                },
                kind: EventKind::Note(
                    Pitch::E4
                        .offset(16)
                        .with_accidental(crate::score::Accidental::Sharp),
                ),
                duration: Duration::Quarter,
            }
            .apply(&mut score)
            .unwrap();
            score.tracks[0].measures[0]
                .dynamics
                .insert(0, crate::score::Dynamic::MezzoForte);
            let layout = PageLayout::new(&score, paper);
            let pdf = directory.0.join(format!("{tag}.pdf"));
            save(&pdf, &layout, "Etude", false).unwrap();
            let output = std::process::Command::new("mutool")
                .args(["draw", "-q", "-r", "72", "-c", "gray", "-F", "pnm", "-o"])
                .arg(directory.0.join(format!("{tag}-%d.pgm")))
                .arg(&pdf)
                .output()
                .expect("run MuPDF");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(layout.pages.len(), expected_count);
            for page in &layout.pages {
                let raster =
                    std::fs::read(directory.0.join(format!("{tag}-{}.pgm", page.number))).unwrap();
                let header = format!("P5\n{width} {height}\n255\n");
                assert!(
                    raster.starts_with(header.as_bytes()),
                    "raster MediaBox for {tag}: {:?}",
                    String::from_utf8_lossy(&raster[..40.min(raster.len())])
                );
                let pixels = &raster[header.len()..];
                let system = &page.systems[0];
                let y = system.y + crate::layout::STAFF_TOP * STAFF_SPACE;
                let has_staff =
                    (y as usize - 1..=y as usize + 1).any(|row| pixels[row * width + 120] < 180);
                assert!(has_staff, "engraved staff on page {}", page.number);
                assert!(pixels[20 * width + 20] > 240, "blank outer margin");
                if page.number == 1 {
                    let note = &system.staff.events[0];
                    let x = (system.x + (note.x - crate::layout::ACCIDENTAL_OFFSET) * STAFF_SPACE)
                        as usize;
                    let top = system.y as usize;
                    assert!(
                        (top - 10..top - 4)
                            .any(|row| (x..x + 6).any(|col| pixels[row * width + col] < 160)),
                        "sharp above the first system on {tag}"
                    );
                    let (x, _) = system.staff.dynamics[0];
                    let x = (system.x + x * STAFF_SPACE) as usize;
                    let baseline =
                        (system.y + system.staff.dynamic_baseline * STAFF_SPACE) as usize;
                    assert!(
                        (baseline - 5..=baseline + 2)
                            .any(|row| (x..x + 10).any(|col| pixels[row * width + col] < 160)),
                        "dynamic below the first system on {tag}"
                    );
                }
            }
            assert!(
                !directory
                    .0
                    .join(format!("{tag}-{}.pgm", expected_count + 1))
                    .exists()
            );
        }
    }
}
