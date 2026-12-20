# Notation

A Rust and Iced notation prototype. It opens a treble staff with two example measures and a blank third measure. Click a notehead to select it, click blank paper to clear the selection, and use the 100% and 200% buttons to zoom.

Choose **Note entry** in the left sidebar to start at the third measure. The sidebar holds durations, rests, and accidentals. Press **1** for whole, **2** for half, **3** for quarter, or **4** for eighth. Type **A–G** to enter a pitch in octave 4, click the staff to place a note directly, or press **R** to enter a rest at the cursor. Entry advances by the chosen duration.

Inserting later in a measure fills preceding gaps in that measure with rests grouped by the beat. Enter into a rest to replace the covered portion and keep the surrounding silence. An existing note can be replaced by an event of the same duration and position. Adding an event and its gap rests is one undo step. [Grouping rests](https://www.open.edu/openlearn/history-the-arts/music/an-introduction-music-theory/content-section-4.2)

Choose **Flat**, **Natural**, or **Sharp** with **-**, **0**, or **=**. The setting applies to keyboard and mouse notes until you change it. The score prints a sign when the pitch alteration changes within a measure and octave, with natural pitches as the default at each barline.

Use **Left** and **Right** to move the entry cursor by an eighth note. Choose **Project → Add measure** or press **M** to append a measure and resume entry there if you reached the end. Use **Undo** and **Redo** above the score, or **Cmd/Ctrl+Z** and **Cmd/Ctrl+Shift+Z**. Press **Esc** or choose **Finish entry** to return to selection.

Two consecutive eighth notes on the same beat share a beam in 4/4. Beams tilt with the pitch contour and stay level for repeated pitches. Rests, gaps, beats, and barlines break the beam. An isolated eighth note retains its flag. [Beam slants in engraving](https://www.steinberg.help/r/dorico-se/6.2/en/dorico/topics/notation_reference/notation_reference_beaming/notation_reference_beaming_slants_c.html)

## Navigating the score

Hold the middle mouse button and drag anywhere in the score area to pan in either view. The scroll wheel, trackpad, and scrollbars also move the score. Dragging or scrolling during playback suspends automatic following until you choose **Resume following**.

## Page preview

Choose **Page view** to edit the score on **Letter** or **A4** paper. Systems wrap between measures and flow onto new pages when needed. The first page shows the score title, and each page has a page number. Note entry, selection, and undo work in both views. The entry cursor scrolls into view as it advances. Use **100%** and **200%** to change magnification, **Esc** to finish note entry, or **Score editor** to return to the continuous staff.

## PDF and printing

Choose **File → Export PDF** to save the current Letter or A4 layout. The PDF uses vector paths for the notation and outlines for score labels. On macOS, choose **File → Print** or press **Cmd+P**, save the PDF, then use **File → Print** in Preview. On other systems, open the exported PDF in your preferred viewer to print it. [Print a PDF in macOS Preview](https://support.apple.com/guide/preview/print-pdfs-and-images-prvw15175/mac)

## Tracks and instruments

Use **Project → Add track** to create another track. Select a track in the left sidebar to edit its staff in either view. Adding a measure extends every track. Playback mixes all tracks, and PDF export prints the selected track.

Each track starts with the **Built-in** sound. On macOS, choose an installed VST3 bundle in the sidebar’s **Instrument** list. Notation looks for bundles in the standard system and user VST3 folders when it launches. [VST3 installation locations](https://steinbergmedia.github.io/vst3_dev_portal/pages/Technical%2BDocumentation/Locations%2BFormat/Plugin%2BLocations.html)

With a VST3 track selected, click **Open plug-in editor** in the sidebar. The plug-in opens in its own macOS window. Changes in that window are used when you start playback again or choose **Play from selection**. Closing the window keeps the edits for the current session. Score files save the instrument assignment. [Steinberg plug-in view documentation](https://steinbergmedia.github.io/vst3_doc/base/classSteinberg_1_1IPlugView.html)

Notation renders the assigned plug-in tracks before playback. It mixes the main output bus down to mono and uses the built-in sound for note-entry previews. Missing or incompatible instruments use the built-in sound for playback and keep their saved assignments. VST3 plug-ins run inside Notation.

## Playback

On macOS, open **Playback → Play** in either score view to hear the score through your default speakers or headphones. Select a note or rest, or place the note-entry cursor, then choose **Play from selection** to start there. The orange playhead moves through the score, and sounding notes turn orange in both views. When paused, the playhead holds its place and note highlights clear. Score edits, undo, redo, and opening a score stop playback. Press **Play** to hear the updated score.

Placing or selecting a note previews its pitch through the current speaker output. Rests stay silent. You can select a note during playback without moving the playhead.

Choose **Playback → Follow playback** to keep the playhead in view in either score view. Scrolling the score yourself suspends following. Choose **Resume following** to bring the playhead back into view, or **Stop following** to turn it off.

Use **Playback → Use silent preview** to work without speaker output, or **Silent playback → Use speakers** to switch back. Other platforms currently offer the silent preview.

## Score files

Use **File → Save** or **Cmd/Ctrl+S** to save a `.notation` file. On the first save, enter a file path such as `~/Desktop/Etude.notation` in the app. **File → Save as** or **Cmd/Ctrl+Shift+S** saves a separate copy. **File → Open** or **Cmd/Ctrl+O** reopens a score. The editor asks before replacing an existing file or opening a score over unsaved edits.

The native score is a versioned plain-text file. Version 2 preserves tracks and instrument assignments alongside the notes and rests. Version 1 scores open as a single track with the built-in instrument. An autosave draft lives separately from the saved score. If the app starts with a draft, **Project → Recover draft** opens it as an unsaved score.

## Run and test

Use Rust 1.88 or newer. From the project root, run:

```sh
cargo run --locked
cargo test --locked
cargo fmt --check
cargo clippy --all-targets --locked
```

With `mutool` installed, run `cargo test --locked mupdf_rasterizes_exported_letter_and_a4_pages -- --ignored` to validate exported files with an independent PDF renderer.

On macOS with an output device, run `cargo test --locked --bin notations default_output_stream_renders_the_example_score -- --ignored` for a short speaker check. To hear the whole score and test the controls, use **Playback → Play** in the editor.

The score fixture lives in `src/score.rs`. Keyboard and mouse entry share the edit command in `src/edit.rs`. Measure spacing, beams, and hit regions use staff spaces in `src/layout.rs`. The staff and page widgets share engraving commands in `src/engraving.rs`. Page geometry lives in `src/page.rs`, and `src/pdf.rs` exports it. The window layout, menus, and file forms live in `src/ui.rs`. File workflows and recovery state live in `src/document.rs`, while the file codec and atomic writes live in `src/project.rs`. See [ROADMAP.md](ROADMAP.md) for the next milestones.

## Fonts

The interface uses ET Book Roman with lining figures. Buttons are underlined text and use ET Book Bold on hover. Leland draws score glyphs, and Leland Text is bundled for musical symbols within text. The engraving glyphs use SMuFL code points, with stem attachments based on Leland's metadata. [SMuFL clefs](https://www.w3.org/2021/03/smufl14/tables/clefs.html) · [SMuFL noteheads](https://www.w3.org/2021/03/smufl14/tables/noteheads.html) · [SMuFL flags](https://www.w3.org/2021/03/smufl14/tables/flags.html) · [SMuFL rests](https://www.w3.org/2021/03/smufl14/tables/rests.html) · [SMuFL accidentals](https://www.w3.org/2021/03/smufl14/tables/standard-accidentals-12-edo.html) · [Leland font metadata](https://github.com/MuseScoreFonts/Leland/blob/main/leland_metadata.json)

## Interface theme

Reuse the label, text button, and dropdown helpers in `src/ui/controls.rs` when adding controls. Edit defaults in `src/ui/theme.rs` for interface typography, spacing, controls, and on-screen score colors. The app owns the active theme, so future settings can update it while the editor is open.

To exercise VST3 rendering without an audio device on macOS, set `NOTATION_TEST_VST3` to the absolute path of an installed instrument and run `cargo test --locked installed_instrument_renders_score_notes_without_an_audio_device -- --ignored`.
