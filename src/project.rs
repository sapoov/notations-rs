use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::score::{
    Accidental, Duration, Dynamic, EventId, EventKind, Instrument, Measure, Pitch, Score,
    ScoreEvent, Track,
};

const FORMAT: &str = "notation-score";
const VERSION: u32 = 3;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub fn read(path: &Path) -> io::Result<Score> {
    decode(&fs::read_to_string(path)?)
}

pub fn save(path: &Path, score: &Score, replace: bool) -> io::Result<()> {
    atomic_write(path, replace, |output| encode(output, score))
}

fn encode(mut output: impl Write, score: &Score) -> io::Result<()> {
    writeln!(output, "{FORMAT} {VERSION}")?;
    writeln!(output, "next-id {}", score.next_event_id())?;
    for track in &score.tracks {
        match &track.instrument {
            Instrument::BuiltIn => writeln!(output, "track builtin")?,
            Instrument::Vst3(path) => {
                // Hex preserves spaces and line breaks in bundle paths.
                write!(output, "track vst3 ")?;
                for byte in path.bytes() {
                    write!(output, "{byte:02x}")?;
                }
                writeln!(output)?;
            }
        }
        for measure in &track.measures {
            writeln!(output, "measure")?;
            for (slot, dynamic) in &measure.dynamics {
                writeln!(output, "dynamic {slot} {dynamic}")?;
            }
            for event in &measure.events {
                let (id, slot, duration) =
                    (event.id.raw(), event.start_slot, event.duration.slots());
                match event.kind {
                    EventKind::Rest => writeln!(output, "rest {id} {slot} {duration}")?,
                    EventKind::Note(pitch) => {
                        let (letter, octave) = pitch.written();
                        let accidental = match pitch.accidental {
                            Accidental::Flat => "flat",
                            Accidental::Natural => "natural",
                            Accidental::Sharp => "sharp",
                        };
                        writeln!(
                            output,
                            "note {id} {slot} {duration} {letter} {octave} {accidental}"
                        )?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn decode(input: &str) -> io::Result<Score> {
    let mut lines = input.lines().enumerate();
    let header = lines.next().and_then(|(_, row)| row.split_once(' '));
    let Some((FORMAT, version)) = header else {
        return Err(invalid("This is not a Notation score."));
    };
    let version: u32 = version
        .parse()
        .map_err(|_| invalid("Invalid score version."))?;
    if !(1..=VERSION).contains(&version) {
        return Err(invalid(format!(
            "Score version {version} is unsupported. This app reads version {VERSION}."
        )));
    }

    let next_id = lines
        .next()
        .and_then(|(_, row)| row.strip_prefix("next-id "))
        .and_then(|id| id.parse().ok())
        .ok_or_else(|| invalid("Missing or invalid next event ID."))?;
    let mut tracks = Vec::new();
    if version == 1 {
        tracks.push(Track::empty(0));
    }
    for (index, row) in lines {
        let mut fields = row.split_whitespace();
        match fields.next() {
            None => {}
            Some("track") if version >= 2 => {
                let instrument = match fields.next() {
                    Some("builtin") => Some(Instrument::BuiltIn),
                    Some("vst3") => fields
                        .next()
                        .and_then(decode_bundle_path)
                        .map(Instrument::Vst3),
                    _ => None,
                };
                let instrument = instrument
                    .filter(|_| fields.next().is_none())
                    .ok_or_else(|| invalid(format!("Invalid instrument on line {}.", index + 1)))?;
                tracks.push(Track {
                    measures: Vec::new(),
                    instrument,
                });
            }
            Some("measure") if fields.next().is_none() => {
                let track = tracks
                    .last_mut()
                    .ok_or_else(|| invalid("A measure needs a track."))?;
                track.measures.push(Measure::default());
            }
            Some("dynamic") if version >= 3 => {
                let error = || invalid(format!("Invalid dynamic on line {}.", index + 1));
                let measure = tracks
                    .last_mut()
                    .and_then(|track| track.measures.last_mut())
                    .ok_or_else(error)?;
                let slot = fields
                    .next()
                    .and_then(|slot| slot.parse().ok())
                    .ok_or_else(error)?;
                let marking = fields.next().ok_or_else(error)?;
                let dynamic = Dynamic::ALL
                    .into_iter()
                    .find(|dynamic| dynamic.marking() == marking)
                    .ok_or_else(error)?;
                if fields.next().is_some() || measure.dynamics.insert(slot, dynamic).is_some() {
                    return Err(error());
                }
            }
            Some(kind @ ("note" | "rest")) => {
                let error = || invalid(format!("Invalid event on line {}.", index + 1));
                let measure = tracks
                    .last_mut()
                    .and_then(|track| track.measures.last_mut())
                    .ok_or_else(error)?;
                let event = decode_event(kind, &mut fields).ok_or_else(error)?;
                if fields.next().is_some() {
                    return Err(error());
                }
                measure.events.push(event);
            }
            Some(_) => {
                return Err(invalid(format!(
                    "Unknown score record on line {}.",
                    index + 1
                )));
            }
        }
    }
    Score::from_saved_tracks(tracks, next_id).map_err(invalid)
}

fn decode_bundle_path(encoded: &str) -> Option<String> {
    if encoded.is_empty() || !encoded.len().is_multiple_of(2) || !encoded.is_ascii() {
        return None;
    }
    let bytes = (0..encoded.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&encoded[index..index + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    String::from_utf8(bytes).ok()
}

fn decode_event<'a>(kind: &str, fields: &mut impl Iterator<Item = &'a str>) -> Option<ScoreEvent> {
    let id = EventId::from_raw(fields.next()?.parse().ok()?);
    let start_slot = fields.next()?.parse().ok()?;
    let duration = match fields.next()? {
        "1" => Duration::Eighth,
        "2" => Duration::Quarter,
        "4" => Duration::Half,
        "8" => Duration::Whole,
        _ => return None,
    };
    let kind = if kind == "note" {
        let &[letter] = fields.next()?.as_bytes() else {
            return None;
        };
        let octave = fields.next()?.parse().ok()?;
        let accidental = match fields.next()? {
            "flat" => Accidental::Flat,
            "natural" => Accidental::Natural,
            "sharp" => Accidental::Sharp,
            _ => return None,
        };
        EventKind::Note(Pitch::from_written(letter, octave, accidental)?)
    } else {
        EventKind::Rest
    };
    Some(ScoreEvent {
        id,
        start_slot,
        duration,
        kind,
    })
}

fn invalid(message: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

struct PendingFile(PathBuf);

impl Drop for PendingFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(crate) fn atomic_write(
    path: &Path,
    replace: bool,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (pending, mut file) = loop {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(".notation-{}-{sequence}.tmp", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => break (PendingFile(temporary), file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };

    let result = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    result?;
    if replace {
        fs::rename(&pending.0, path)?;
    } else {
        // A concurrent creator keeps its file even if it appeared after the path check.
        fs::hard_link(&pending.0, path)?;
    }

    #[cfg(unix)]
    let _ = File::open(parent).and_then(|dir| dir.sync_all());

    Ok(())
}

pub fn score_path(input: &str) -> io::Result<PathBuf> {
    let input = input.trim();
    if input.is_empty() {
        return Err(invalid("Enter a score file path."));
    }
    let path = if let Some(tail) = input.strip_prefix("~/") {
        user_home()
            .ok_or_else(|| invalid("The home directory could not be found."))?
            .join(tail)
    } else {
        PathBuf::from(input)
    };
    if path.file_name().is_none() {
        return Err(invalid("Enter a file name."));
    }
    std::path::absolute(path)
}

fn user_home() -> Option<PathBuf> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub fn recovery_path() -> Option<PathBuf> {
    let data = if cfg!(target_os = "macos") {
        user_home()?.join("Library/Application Support")
    } else if cfg!(windows) {
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| user_home().map(|home| home.join(".local/share")))?
    };
    Some(data.join("Notation").join("recovery.notation"))
}

pub fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_else(|| OsStr::new("Score"))
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
pub(crate) use tests::TestDirectory;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::{InsertEvent, ScorePosition};

    pub(crate) struct TestDirectory(pub PathBuf);

    impl TestDirectory {
        pub(crate) fn new() -> Self {
            let base = std::env::temp_dir();
            loop {
                let number = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
                let path = base.join(format!("notation-test-{}-{number}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("create test directory: {error}"),
                }
            }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn legacy_scores_and_multiple_track_assignments_round_trip() {
        let old = "notation-score 1
next-id 1
measure
note 0 0 2 C 4 natural
";
        let mut score = decode(old).unwrap();
        assert_eq!(score.tracks.len(), 1);
        assert_eq!(score.tracks[0].instrument, Instrument::BuiltIn);
        let measure_count = score.measure_count();
        score.tracks.push(Track::empty(measure_count));
        score.tracks[1].instrument =
            Instrument::Vst3("/Library/Audio/Plug-Ins/VST3/Test ☃.vst3".into());
        let inserted = InsertEvent {
            position: ScorePosition {
                measure: 0,
                slot: 0,
            },
            kind: EventKind::Note(Pitch::E4),
            duration: Duration::Quarter,
        }
        .apply_to(&mut score, 1)
        .unwrap()
        .event;
        assert_eq!(inserted.id.raw(), 1);

        let mut bytes = Vec::new();
        encode(&mut bytes, &score).unwrap();
        assert_eq!(decode(std::str::from_utf8(&bytes).unwrap()).unwrap(), score);
        assert!(
            decode(
                "notation-score 2
next-id 0
track builtin
measure
track builtin
"
            )
            .is_err()
        );
        assert!(
            decode(
                "notation-score 2
next-id 0
track vst3 é
measure
"
            )
            .is_err()
        );
        assert!(
            decode(
                "notation-score 2
next-id 1
track builtin
measure
rest 0 0 1
track builtin
measure
rest 0 0 1
"
            )
            .is_err()
        );
    }

    #[test]
    fn dynamics_round_trip_and_legacy_tracks_load_without_markings() {
        let legacy = "notation-score 2\nnext-id 0\ntrack builtin\nmeasure\n";
        let mut score = decode(legacy).unwrap();
        let markings = &mut score.tracks[0].measures[0].dynamics;
        assert!(markings.is_empty());
        markings.insert(1, Dynamic::Pianissimo);
        markings.insert(7, Dynamic::Fortissimo);

        let mut bytes = Vec::new();
        encode(&mut bytes, &score).unwrap();
        let saved = std::str::from_utf8(&bytes).unwrap();
        assert_eq!(decode(saved).unwrap(), score);
        assert!(decode(&saved.replace("dynamic 7", "dynamic 1")).is_err());
        assert!(decode(&saved.replace("dynamic 7", "dynamic 8")).is_err());
    }

    #[test]
    fn round_trip_reopens_measures_rests_pitch_spellings_timing_and_ids() {
        let directory = TestDirectory::new();
        let path = directory.0.join("example.notation");
        let mut score = Score::example();
        score.tracks[0].measures.push(Measure::default());
        for (slot, kind) in [
            (
                0,
                EventKind::Note(Pitch::E4.with_accidental(Accidental::Flat)),
            ),
            (1, EventKind::Rest),
            (
                3,
                EventKind::Note(Pitch::E4.with_accidental(Accidental::Sharp)),
            ),
        ] {
            InsertEvent {
                position: ScorePosition { measure: 2, slot },
                duration: Duration::Eighth,
                kind,
            }
            .apply(&mut score)
            .unwrap();
        }
        save(&path, &score, false).unwrap();
        let mut reopened = read(&path).unwrap();
        assert_eq!(score, reopened);
        let inserted = InsertEvent {
            position: ScorePosition {
                measure: 2,
                slot: 4,
            },
            duration: Duration::Eighth,
            kind: EventKind::Note(Pitch::E4),
        }
        .apply(&mut reopened)
        .unwrap();
        assert_eq!(inserted.event.id.raw(), score.next_event_id());
    }

    #[test]
    fn malformed_and_unsupported_scores_are_rejected() {
        for bad in [
            "notation-score 2\nnewer-format",
            "notation-score 1\nnext-id 1\n",
            "notation-score 1\nnext-id 1\nmeasure\nnote 0 7 2 E 4 natural",
            "notation-score 1\nnext-id 2\nmeasure\nrest 0 0 2\nrest 1 1 2",
            "notation-score 1\nnext-id 1\nmeasure\nrest 0 0 1\nmeasure\nrest 0 1 1",
            "notation-score 1\nnext-id 1\nmeasure\nrest 1 0 1",
            "notation-score 1\nnext-id 1\nmeasure\nnote 0 0 2 H 4 flat",
        ] {
            assert_eq!(
                decode(bad).unwrap_err().kind(),
                io::ErrorKind::InvalidData,
                "{bad}"
            );
        }
    }

    #[test]
    fn partial_writes_and_unconfirmed_replacement_keep_the_previous_file() {
        let directory = TestDirectory::new();
        let path = directory.0.join("score.notation");
        let original = Score::example();
        save(&path, &original, false).unwrap();
        let error = atomic_write(&path, true, |output| {
            output.write_all(b"partial")?;
            Err(io::Error::other("simulated interruption"))
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "simulated interruption");

        let mut changed = Score::example();
        changed.tracks[0].measures.push(Measure::default());
        assert_eq!(
            save(&path, &changed, false).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(read(&path).unwrap(), original);
        assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
        save(&path, &changed, true).unwrap();
        assert_eq!(read(&path).unwrap(), changed);
    }
}
