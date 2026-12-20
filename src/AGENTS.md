# Repository Guidelines

## Project Structure

Notation is a Rust desktop score editor built with Iced. The application entry point is `src/main.rs`. The library exposes the score model, editing operations, and playback through `src/lib.rs`. Put notation changes in `src/score.rs` and `src/edit.rs`, and keep the playback timeline and instrument code in `src/playback.rs` and `src/playback/`.

Staff layout lives in `src/layout.rs`. The staff view, page preview, and PDF export share drawing commands from `src/engraving.rs`. Keep document workflows in `src/document.rs`, project serialization in `src/project.rs`, and reusable UI components in `src/ui/`. Bundled fonts live in `assets/fonts/`. The macOS VST3 bindings are vendored under `vendor/vst3/`.

## Build, Test, and Development

Use Rust 1.88 or newer. Run these commands from the directory containing `Cargo.toml` (one level above this guide).

- `cargo build --locked` compiles the project with the checked-in lockfile.
- `cargo run --locked` or `make run` launches the editor.
- `cargo test --locked` runs the default test suite.
- `cargo fmt --check` checks formatting, and `cargo clippy --all-targets --locked` checks lints across targets.

## Coding Style and Naming

Use rustfmt’s default four-space indentation, `snake_case` for modules and functions, and `UpperCamelCase` for types. Keep page coordinates in points and drawing and hit-testing coordinates in staff spaces.

## Testing

Place Rust tests in the owning module’s `#[cfg(test)]` block. Name each `#[test]` function for the behavior it verifies, such as `note_spacing_respects_beats_and_measure_boundaries`. Add a regression test for bug fixes. Run focused tests with `cargo test --locked <filter>`. See the root `README.md` for opt-in checks that require MuPDF, a macOS audio device, or an installed VST3 instrument.

## Commits and Pull Requests

Use short, imperative commit subjects, such as “Preserve note IDs when reopening scores.” In the pull request, explain the reason for the change and report the checks you ran. Link relevant issues and include screenshots for visible interface changes.
