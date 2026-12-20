use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::edit::ScorePosition;
use crate::page::PageLayout;
use crate::{App, EditFocus, pdf, project};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAction {
    Open,
    Save,
    SaveAs,
    ExportPdf,
    Print,
    Recover,
    DiscardRecovery,
    Confirm,
    Cancel,
}

impl FileAction {
    pub(crate) fn pdf(self) -> bool {
        matches!(self, Self::ExportPdf | Self::Print)
    }
}

#[derive(Debug, Clone)]
pub enum FileMessage {
    Action(FileAction),
    PathChanged(String),
}

pub(crate) struct FileDialog {
    pub action: FileAction,
    pub input: String,
    pub confirm: bool,
}

pub struct Document {
    pub path: Option<PathBuf>,
    saved_revision: Option<u64>,
    dialog: Option<FileDialog>,
    recovery: Option<PathBuf>,
    recoverable: bool,
    own_recovery: bool,
    feedback: Option<String>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            path: None,
            saved_revision: Some(0),
            dialog: None,
            recovery: None,
            recoverable: false,
            own_recovery: false,
            feedback: None,
        }
    }
}

impl Document {
    pub fn session() -> Self {
        Self::with_recovery(project::recovery_path())
    }

    fn with_recovery(recovery: Option<PathBuf>) -> Self {
        let mut document = Self {
            recovery,
            ..Self::default()
        };
        if let Some(path) = &document.recovery {
            match path.try_exists() {
                Ok(exists) => document.recoverable = exists,
                Err(error) => {
                    document.feedback =
                        Some(format!("Could not check for a recovery draft. {error}"))
                }
            }
        }
        document
    }

    pub fn dirty(&self, revision: u64) -> bool {
        self.saved_revision != Some(revision)
    }

    pub(crate) fn dialog(&self) -> Option<&FileDialog> {
        self.dialog.as_ref()
    }

    pub(crate) fn has_recovery(&self) -> bool {
        self.recoverable
    }

    pub fn dialog_open(&self) -> bool {
        self.dialog.is_some()
    }

    pub fn heading(&self, revision: u64) -> String {
        let name = match &self.path {
            Some(path) => project::name(path),
            None if self.saved_revision.is_none() => "Recovered score".to_owned(),
            None => "Example score".to_owned(),
        };
        if self.dirty(revision) {
            format!("{name} *")
        } else {
            name
        }
    }

    pub fn print_title(&self) -> std::borrow::Cow<'_, str> {
        match self.path.as_ref().and_then(|path| path.file_stem()) {
            Some(stem) => stem.to_string_lossy(),
            None if self.saved_revision.is_none() => "Recovered score".into(),
            None => "Example score".into(),
        }
    }

    fn discard_recovery(&mut self) -> io::Result<()> {
        if let Some(path) = &self.recovery {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        self.own_recovery = false;
        self.recoverable = false;
        Ok(())
    }

    fn remove_own_recovery(&mut self) {
        if self.own_recovery
            && let Err(error) = self.discard_recovery()
        {
            self.feedback = Some(format!(
                "The previous recovery draft could not be removed. {error}"
            ));
        }
    }

    fn check_project_path(&self, path: &Path) -> io::Result<()> {
        if let Some(recovery) = &self.recovery
            && path.file_name() == recovery.file_name()
            && (path == recovery
                || path
                    .parent()
                    .and_then(|dir| dir.canonicalize().ok())
                    .zip(recovery.parent().and_then(|dir| dir.canonicalize().ok()))
                    .is_some_and(|(parent, recovery_parent)| parent == recovery_parent))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose a path outside the recovery file.",
            ));
        }
        Ok(())
    }
}

impl App {
    pub fn update_file(&mut self, message: FileMessage) {
        match message {
            FileMessage::PathChanged(input) => {
                if let Some(dialog) = &mut self.document.dialog {
                    dialog.input = input;
                    dialog.confirm = false;
                    self.document.feedback = None;
                }
            }
            FileMessage::Action(action) => match action {
                FileAction::Open
                | FileAction::SaveAs
                | FileAction::ExportPdf
                | FileAction::Print => {
                    self.open_file_dialog(action);
                }
                FileAction::Save => match self.document.path.clone() {
                    Some(path) => self.save_to(path, true),
                    None => self.open_file_dialog(FileAction::SaveAs),
                },
                FileAction::Cancel => {
                    self.document.dialog = None;
                    self.document.feedback = None;
                }
                FileAction::Confirm => self.confirm_file_dialog(),
                FileAction::Recover => self.recover_score(),
                FileAction::DiscardRecovery => match self.document.discard_recovery() {
                    Ok(()) => {
                        self.document.feedback = Some("Recovery draft discarded.".to_owned());
                        self.sync_recovery();
                    }
                    Err(error) => {
                        self.document.feedback =
                            Some(format!("Could not discard the draft. {error}"))
                    }
                },
            },
        }
    }

    fn open_file_dialog(&mut self, action: FileAction) {
        let input = if action.pdf() {
            self.document.path.as_ref().map_or_else(
                || "score.pdf".to_owned(),
                |path| path.with_extension("pdf").to_string_lossy().into_owned(),
            )
        } else if action == FileAction::SaveAs {
            self.document.path.as_ref().map_or_else(
                || "score.notation".to_owned(),
                |path| path.to_string_lossy().into_owned(),
            )
        } else {
            String::new()
        };
        self.document.dialog = Some(FileDialog {
            action,
            input,
            confirm: false,
        });
        self.document.feedback = None;
    }

    fn confirm_file_dialog(&mut self) {
        let Some(dialog) = &self.document.dialog else {
            return;
        };
        let mut path = match project::score_path(&dialog.input) {
            Ok(path) => path,
            Err(error) => {
                self.document.feedback = Some(error.to_string());
                return;
            }
        };
        let action = dialog.action;
        let confirmed = dialog.confirm;
        if action.pdf() {
            if path.extension().is_none() {
                path.set_extension("pdf");
            }
            if !path
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|value| value.eq_ignore_ascii_case("pdf"))
            {
                self.document.feedback = Some("Choose a file name ending in .pdf.".to_owned());
                return;
            }
            if self.document.path.as_ref().is_some_and(|current| {
                current == &path
                    || current
                        .canonicalize()
                        .ok()
                        .zip(path.canonicalize().ok())
                        .is_some_and(|(left, right)| left == right)
            }) {
                self.document.feedback = Some("Choose a different path for the PDF.".to_owned());
                return;
            }
        } else if action == FileAction::SaveAs && path.extension().is_none() {
            path.set_extension("notation");
        }
        if let Err(error) = self.document.check_project_path(&path) {
            self.document.feedback = Some(error.to_string());
            return;
        }
        if action == FileAction::Open {
            if self.document.dirty(self.revision()) && !confirmed {
                self.confirm_again("Opening this score will discard the current unsaved changes.");
                return;
            }
            match project::read(&path) {
                Ok(score) => {
                    self.load_score(score, Some(path));
                    self.document.feedback = Some("Score opened.".to_owned());
                }
                Err(error) => {
                    self.document.feedback = Some(format!("Could not open the score. {error}"))
                }
            }
        } else {
            let same_file = !action.pdf() && self.document.path.as_ref() == Some(&path);
            let exists = match path.try_exists() {
                Ok(exists) => exists,
                Err(error) => {
                    self.document.feedback =
                        Some(format!("Could not check the destination. {error}"));
                    return;
                }
            };
            if exists && !same_file && !confirmed {
                self.confirm_again("A file already exists at this path. Replace it?");
                return;
            }
            let replace = same_file || (exists && confirmed);
            if action.pdf() {
                self.export_pdf(path, replace, action == FileAction::Print);
            } else {
                self.save_to(path, replace);
            }
        }
    }

    fn export_pdf(&mut self, path: PathBuf, replace: bool, open_for_print: bool) {
        let fallback;
        let layout = if let Some(layout) = &self.preview {
            layout
        } else {
            fallback = PageLayout::for_track(&self.score, self.paper, self.focus.track);
            &fallback
        };
        match pdf::save(&path, layout, &self.document.print_title(), replace) {
            Ok(()) => {
                self.document.dialog = None;
                self.document.feedback = Some(if open_for_print {
                    match open_pdf_for_printing(&path) {
                        Ok(()) => format!(
                            "Opened {}. Use the PDF viewer’s Print command.",
                            project::name(&path)
                        ),
                        Err(error) => format!(
                            "Saved {}. Could not open the viewer. {error}",
                            project::name(&path)
                        ),
                    }
                } else {
                    format!("Exported {}.", project::name(&path))
                });
            }
            Err(error) => {
                self.document.feedback = Some(format!("Could not export the PDF. {error}"))
            }
        }
    }

    fn confirm_again(&mut self, warning: &str) {
        if let Some(dialog) = &mut self.document.dialog {
            dialog.confirm = true;
        }
        self.document.feedback = Some(warning.to_owned());
    }

    fn save_to(&mut self, path: PathBuf, replace: bool) {
        match self
            .document
            .check_project_path(&path)
            .and_then(|()| project::save(&path, &self.score, replace))
        {
            Ok(()) => {
                self.document.feedback = Some(format!("Saved {}.", project::name(&path)));
                self.document.path = Some(path);
                self.document.saved_revision = Some(self.revision());
                self.document.dialog = None;
                self.document.remove_own_recovery();
            }
            Err(error) => {
                self.document.feedback = Some(format!("Could not save the score. {error}"))
            }
        }
    }

    fn load_score(&mut self, score: crate::score::Score, path: Option<PathBuf>) {
        self.document.remove_own_recovery();
        self.document.saved_revision = path.as_ref().map(|_| 0);
        self.document.path = path;
        self.document.dialog = None;
        #[cfg(target_os = "macos")]
        self.instrument_editors.clear();
        self.score = score;
        self.invalidate_playback();
        self.undo.clear();
        self.redo.clear();
        self.entering = false;
        self.viewport = Default::default();
        self.page_viewport = Default::default();
        self.refresh_edit(EditFocus {
            track: 0,
            selection: None,
            cursor: Some(ScorePosition {
                measure: 0,
                slot: 0,
            }),
        });
    }

    fn recover_score(&mut self) {
        if !self.document.recoverable {
            return;
        }
        if self.document.dirty(self.revision()) {
            self.document.feedback =
                Some("Save the current score before recovering the previous draft.".to_owned());
            return;
        }
        if let Some(path) = &self.document.recovery {
            match project::read(path) {
                Ok(score) => {
                    self.load_score(score, None);
                    self.document.recoverable = false;
                    self.document.own_recovery = true;
                    self.document.feedback =
                        Some("Draft recovered. Save it to a score file.".to_owned());
                }
                Err(error) => {
                    self.document.feedback = Some(format!("Could not recover the draft. {error}"))
                }
            }
        }
    }

    pub fn sync_recovery(&mut self) {
        if !self.document.dirty(self.revision()) {
            self.document.remove_own_recovery();
            return;
        }
        if self.document.recoverable {
            self.document.feedback = Some(
                "A previous draft is waiting. Save this score to keep your changes.".to_owned(),
            );
            return;
        }
        if let Some(path) = &self.document.recovery {
            let directory = path.parent().expect("recovery file has a parent directory");
            match fs::create_dir_all(directory)
                .and_then(|()| project::save(path, &self.score, self.document.own_recovery))
            {
                Ok(()) => self.document.own_recovery = true,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    self.document.recoverable = true;
                    self.document.feedback = Some(
                        "Another recovery draft exists. Save this score separately.".to_owned(),
                    );
                }
                Err(error) => {
                    self.document.feedback =
                        Some(format!("Could not update the recovery draft. {error}"))
                }
            }
        }
    }

    pub fn file_feedback(&self) -> &str {
        self.document.feedback.as_deref().unwrap_or("")
    }
}

#[cfg(target_os = "macos")]
fn open_pdf_for_printing(path: &Path) -> io::Result<()> {
    let result = std::process::Command::new("/usr/bin/open")
        .args(["-a", "Preview"])
        .arg(path)
        .status()?;
    if result.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            "Open the exported PDF manually to print it.",
        ))
    }
}

#[cfg(not(target_os = "macos"))]
fn open_pdf_for_printing(_: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Open the exported PDF manually to print it.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;
    use crate::project::TestDirectory;
    use crate::score::{EventKind, Pitch, Score};

    fn action(app: &mut App, action: FileAction) {
        let _ = app.update_and_reveal(Message::File(FileMessage::Action(action)));
    }

    fn path(app: &mut App, path: &Path) {
        let _ = app.update_and_reveal(Message::File(FileMessage::PathChanged(
            path.to_string_lossy().into_owned(),
        )));
    }

    #[test]
    fn exporting_pdf_keeps_the_score_dirty_and_uses_preview_paper() {
        let directory = TestDirectory::new();
        let target = directory.0.join("example.pdf");
        let mut app = App::default();
        app.update(Message::SetPreview(true));
        app.update(Message::SetPaper(crate::page::Paper::A4));
        app.update(Message::AddMeasure);
        let revision = app.revision();

        action(&mut app, FileAction::ExportPdf);
        path(&mut app, &target);
        action(&mut app, FileAction::Confirm);
        let bytes = std::fs::read(&target).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.4"));
        assert!(
            bytes
                .windows(b"/MediaBox [0 0 595.276 841.890]".len())
                .any(|bytes| bytes == b"/MediaBox [0 0 595.276 841.890]")
        );
        assert!(app.document.dirty(revision));
        assert_eq!(app.revision(), revision);
        assert!(app.document.path.is_none());
        assert!(!app.document.dialog_open());

        action(&mut app, FileAction::ExportPdf);
        path(&mut app, &target);
        action(&mut app, FileAction::Confirm);
        assert!(app.document.dialog.as_ref().unwrap().confirm);
        assert_eq!(std::fs::read(&target).unwrap(), bytes);
    }

    #[test]
    fn save_reopen_and_failed_save_keep_the_correct_revision() {
        let directory = TestDirectory::new();
        let target = directory.0.join("score.notation");
        let failed = directory.0.join("missing").join("score.notation");
        let mut app = App::default();
        app.update(Message::SetEntry(true));
        app.update(Message::EnterAtCursor(EventKind::Note(Pitch::E4)));

        action(&mut app, FileAction::Save);
        path(&mut app, &target);
        action(&mut app, FileAction::Confirm);
        let saved = app.revision();
        assert_eq!(app.document.path.as_deref(), Some(target.as_path()));
        assert!(!app.document.dirty(saved));
        assert_eq!(project::read(&target).unwrap(), app.score);

        app.update(Message::AddMeasure);
        action(&mut app, FileAction::SaveAs);
        path(&mut app, &failed);
        action(&mut app, FileAction::Confirm);
        assert!(app.document.dirty(app.revision()));
        assert!(app.document.dialog_open());
        assert_eq!(app.document.path.as_deref(), Some(target.as_path()));
        assert_eq!(project::read(&target).unwrap().tracks[0].measures.len(), 3);
        assert_eq!(app.score.tracks[0].measures.len(), 4);

        action(&mut app, FileAction::Open);
        path(&mut app, &target);
        action(&mut app, FileAction::Confirm);
        assert!(app.document.dialog.as_ref().unwrap().confirm);
        assert_eq!(app.score.tracks[0].measures.len(), 4);
        action(&mut app, FileAction::Confirm);
        assert_eq!(project::read(&target).unwrap(), app.score);
        assert!(app.undo.is_empty());
        assert!(!app.document.dirty(app.revision()));
    }

    #[test]
    fn a_restart_recovers_unsaved_changes_separate_from_the_saved_score() {
        let directory = TestDirectory::new();
        let draft = directory.0.join("recovery.notation");
        let target = directory.0.join("saved.notation");
        let mut first = App {
            document: Document::with_recovery(Some(draft.clone())),
            ..App::default()
        };
        action(&mut first, FileAction::Save);
        path(&mut first, &target);
        action(&mut first, FileAction::Confirm);
        first.update(Message::SetEntry(true));
        let _ = first.update_and_reveal(Message::EnterAtCursor(EventKind::Note(Pitch::E4)));
        let original = project::read(&target).unwrap();
        assert_ne!(original, first.score);
        assert_eq!(project::read(&draft).unwrap(), first.score);
        drop(first);

        let mut reopened = App {
            document: Document::with_recovery(Some(draft.clone())),
            ..App::default()
        };
        assert!(reopened.document.recoverable);
        action(&mut reopened, FileAction::Recover);
        assert!(reopened.document.dirty(reopened.revision()));
        assert!(reopened.document.path.is_none());
        assert_eq!(project::read(&draft).unwrap(), reopened.score);

        let restored = directory.0.join("restored.notation");
        action(&mut reopened, FileAction::Save);
        path(&mut reopened, &restored);
        action(&mut reopened, FileAction::Confirm);
        assert_eq!(project::read(&restored).unwrap(), reopened.score);
        assert_eq!(project::read(&target).unwrap(), original);
        assert!(!draft.exists());
    }

    #[test]
    fn opening_invalid_file_preserves_score_and_undo_history() {
        let directory = TestDirectory::new();
        let target = directory.0.join("invalid.notation");
        fs::write(&target, "notation-score 200\n").unwrap();
        let mut app = App::default();
        app.update(Message::AddMeasure);
        let revision = app.revision();
        action(&mut app, FileAction::Open);
        path(&mut app, &target);
        action(&mut app, FileAction::Confirm);
        action(&mut app, FileAction::Confirm);
        assert_eq!(app.revision(), revision);
        assert_eq!(
            app.score.tracks[0].measures.len(),
            Score::example().tracks[0].measures.len() + 2
        );
        assert!(app.file_feedback().contains("unsupported"));
    }

    #[test]
    fn opening_another_score_invalidates_playback_even_with_the_same_undo_revision() {
        use crate::editor_playback::PlaybackAction;

        let directory = TestDirectory::new();
        let target = directory.0.join("other.notation");
        project::save(&target, &Score::example(), false).unwrap();

        let mut app = App::default();
        app.update(Message::Playback(PlaybackAction::Play));
        assert_eq!(app.revision(), 0);
        action(&mut app, FileAction::Open);
        path(&mut app, &target);
        action(&mut app, FileAction::Confirm);
        assert_eq!(app.revision(), 0);
        assert_eq!(app.score.tracks[0].measures.len(), 2);
        assert!(app.playback.as_ref().unwrap().report().needs_score);

        app.update(Message::Playback(PlaybackAction::Play));
        assert!(!app.playback.as_ref().unwrap().report().needs_score);
        assert!(app.playback_feedback.is_none());
    }

    #[test]
    fn another_session_cannot_overwrite_an_existing_recovery_draft_on_first_edit() {
        let directory = TestDirectory::new();
        let draft = directory.0.join("recovery.notation");
        let mut first = App {
            document: Document::with_recovery(Some(draft.clone())),
            ..App::default()
        };
        let mut second = App {
            document: Document::with_recovery(Some(draft.clone())),
            ..App::default()
        };
        let _ = first.update_and_reveal(Message::AddMeasure);
        second.update(Message::SetEntry(true));
        let _ = second.update_and_reveal(Message::EnterAtCursor(EventKind::Rest));

        assert_ne!(second.score, first.score);
        assert_eq!(project::read(&draft).unwrap(), first.score);
        assert!(second.document.recoverable);
        assert!(second.document.dirty(second.revision()));
    }
}
