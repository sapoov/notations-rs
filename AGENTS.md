# Repository Guidelines

## Project Structure

The Rust and Iced app lives in `src/`. The library shares notation in `score.rs`, edits in `edit.rs`, the performance timeline in `playback.rs`, and the built-in instrument in `playback/instrument.rs`. Keep staff layout in `layout.rs`. Page and staff widgets use the shared engraving commands in `engraving.rs`, as does `pdf.rs`. Both score views use middle-button panning in `ui/pan_viewport.rs`. Keep window layout, menus, and dialogs in `ui.rs`, reusable controls in `ui/controls.rs`, and theme defaults in `ui/theme.rs`. Keep document workflows in `document.rs` and the native file format in `project.rs`. Bundled fonts live in `assets/fonts/`. Keep focused tests alongside the code they cover.

## Build, Test, and Development Commands

Use Rust 1.88 or newer. From the repository root, run `cargo run --locked` to launch, `cargo test --locked` to test, and `cargo fmt --check` and `cargo clippy --all-targets --locked` to check formatting and lints. Add `--offline` to Cargo build, run, test, and Clippy commands when the dependencies are cached.

## Coding Style and Naming

Follow the conventions of the selected language for indentation, filenames, and identifiers. Once a formatter or linter is configured, run it on changed files before submitting a pull request. Use names that describe the responsibility of each module and keep formatting changes focused on the files you edit.

## Testing

Use the framework's test discovery and naming conventions once they are established. Name tests for the behavior they verify. Add regression coverage when fixing a bug, and record the commands and results in the pull request. Set any coverage target alongside the test configuration.

Use a separate Cargo target directory for temporary GUI test apps that share the main app's package name. Sharing the target directory can replace the desktop executable with the test app. After GUI checks, verify that the repository's `cargo run --locked` launches the desktop app.

## Commits and Pull Requests

Until Git history establishes a convention, use short, imperative commit subjects. In pull requests, explain the purpose of the change and how you verified it. Link relevant issues and include screenshots for visible interface changes.

## Roadmap Workflow

When the user says “next,” implement and test the next unfinished slice in `ROADMAP.md`. Both score views share note entry, and the app supports project files, PDF export, and the macOS Preview print handoff. Tracks share a measure timeline, use per-track instrument assignments, and mix during playback. macOS VST3 bundles render ahead of playback in `playback/vst3_host.rs`. Native plug-in windows and controller changes live in `playback/vst3_host/editor.rs` and stay on the main thread. The VST3 device-free smoke test uses `NOTATION_TEST_VST3`. The timed human entry trial and physical print comparison remain open. The Playback menu uses `editor_playback.rs` with macOS CPAL output in `speaker_output.rs`. Both views draw a playhead, highlight sounding notes, and offer optional following that yields to manual scrolling. Placing or selecting a note previews its pitch through the same output. Speaker playback was confirmed on the user's Mac, while live device timing remains unmeasured. The scrub control and presentation mode are deferred. Next, begin the notation and interchange slices in section 6 of `ROADMAP.md`. Keep page coordinates in points, drawing and hit-testing in staff spaces, and staff lines visible through open half-note heads.
