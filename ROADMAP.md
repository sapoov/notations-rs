# Notation app roadmap

Build a Rust desktop score editor with Iced. The first release should let someone enter, correct, save, and print a short melody. Later releases add multistaff scores, playback with a built-in instrument, a horizontal reading view that follows the music, and VST3 instruments. Deliver each milestone as a runnable application with a small score that exercises its new behavior.

The app uses Iced 0.14. Use ET Book throughout the interface, Leland for engraved symbols, and Leland Text for music symbols embedded in text. Display buttons as underlined text with a bold hover state. Start with the existing macOS development environment. Treat Windows and Linux as follow-on targets, and record OS and CPU architecture separately when testing audio devices and plug-ins.

## Milestones and release gates

| Milestone | User-visible result | Release gate |
| --- | --- | --- |
| 0. Staff prototype | Open a window with a real, clickable staff | Glyph placement and hit testing agree at two zoom levels |
| 1. Entry and editing | Enter and revise a single-staff melody with keyboard or mouse | Complete the reference entry task and undo every edit |
| 2. Score files | Save, reopen, and recover an editable score | Round trips, failed saves, and recovery preserve score content |
| 3. Page view and print | Preview, export PDF, and print a paginated score | Preview and exported pages share layout, with correct paper size and margins |
| 4. Built-in playback | Listen and start from a selected measure | Offline timing and audio device checks pass |
| 5. Continuous view | Follow playback on an unpaginated horizontal staff | Cursor, audio, and scroll stay synchronized through seeks and tempo changes |
| 6. Richer scores and interchange | Edit multistaff music and exchange a defined MusicXML subset | Fixtures preserve supported semantics and report unsupported elements |
| 7. VST3 instruments | Route score parts to tested third-party instruments | Playback, state recall, and failure recovery pass on the supported platform |

## Architecture

Keep a single Rust package until a second binary or independently reusable crate justifies a workspace. Introduce modules as the milestones need them.

| Module | Responsibility |
| --- | --- |
| `score` | Parts, staves, measures, voices, pitches, rhythmic events, and validation |
| `edit` | Commands, input cursor, selection, and undo/redo transactions |
| `layout` | Measure spacing, systems, pages, positions, and hit regions |
| `ui` | Iced messages, dialogs, viewport, zoom, and input bindings |
| `project` | Versioned native files, migrations, safe saves, and recovery |
| `playback` | Score-to-performance conversion, transport, and the built-in instrument |
| `vst3` | Optional native host adapter, plug-in discovery, and state restoration |

- Give measures and editable objects stable IDs. Keep selection and playback references meaningful across edits and layout changes. Represent musical time with exact rational values and distinguish written pitch from sounding pitch. Preserve written spelling even when two pitches sound alike.
- Apply edits as transactions. A command validates its changes before committing, updates the selection, and records one undo step for one visible user action. Keep viewport position and transport state out of score undo history.
- Convert score snapshots into a render list containing positioned glyphs, strokes, text, and hit regions. Use staff spaces for engraving coordinates. Render that list through Iced in both views and through a PDF backend for export. Use the same layout positions for drawing, selection, and cursor placement.
- Convert a score snapshot separately into a performance timeline. Maintain a mapping from each playback occurrence to its written score location so repeats can revisit the same notes. Publish edits to playback at a defined boundary. Start with stopping playback on a score edit and rebuild before the next play.
- Keep audio callbacks independent of Iced. Prepare work and buffers outside the callback, use bounded queues for commands and meter/position reports, and keep allocation, blocking locks, file I/O, and UI drawing off the callback path.

## 0. Prove rendering and interaction

Replace the greeting with a window showing one treble staff, a barline, and several notes. Use an Iced Canvas for staff drawing and pointer input. Verify the bundled Leland glyphs and obtain matching SMuFL font metadata for anchors and metrics where available. Measure staff spacing, stem attachment, and notehead bounds in staff-space coordinates. [Iced Canvas](https://docs.rs/iced/0.14.0/iced/widget/canvas/index.html) · [SMuFL specification](https://www.w3.org/2021/03/smufl14/)

**Test as you go.** Use a deterministic fixture with notes on lines, in spaces, and on ledger lines. Assert staff positions and hit targets numerically. Check the fixture visually at normal zoom, at 200%, and on a high-density display. A click on a note should select the same object at each zoom.

## 1. Make a melody quick to enter and correct

Start with one treble staff, one voice, 4/4, and a small pitch range that includes ledger lines. Support eighth through whole notes, rests, basic accidentals, selection, deletion, and undo/redo. Show the active duration and insertion point. A click on the staff sets pitch, while letter keys enter pitches and advance the input cursor. Bind duration keys and a rest key, and allow octave correction during entry. Expose the same actions through visible controls. Ignore score shortcuts while a text field or dialog owns keyboard focus.

Represent empty space as an expandable rest or explicit gap according to the editing command. Define what happens when a note replaces existing material and when it would exceed the measure. For the first version, keep overflow explicit and reject that edit with feedback. Add automatic splitting across barlines when tied notes arrive. Make undo restore both musical content and the insertion position.

**Test as you go.** Test exact duration totals, pitch spelling, bar boundaries, editing an existing note, and undo/redo after branching history. Run a keyboard-only and a mixed mouse/keyboard task. Enter an eight-bar melody with mixed durations, rests, and an accidental, correct two mistakes, then repeat after a day away. Record the time, unnecessary mode changes, and points where the next action was unclear. Target two minutes after one practice run and use the recordings to adjust shortcuts before building more entry modes.

**Later input improvements.** Add step-time MIDI entry after keyboard entry is stable. Share the edit commands, define chord capture and octave behavior, and test synthetic MIDI events before device testing. Treat real-time MIDI recording and quantization as a separate feature with tempo, overlap, and human timing fixtures.

**Progress.** The eight-bar fixture passes scripted keyboard and mixed mouse/keyboard entry with a single switch into entry mode. It covers mixed durations, rests, sharps, flats, a natural cancellation, and two pitch corrections. Adding measures and moving the cursor with arrow keys support this workflow. The timed human trial and its repeat after a day away are still open.

## 2. Save, reopen, and recover

The native `.notation` format starts with an explicit schema version. Version 1 stores measures, events, and the next event ID. Version 2 adds tracks and per-track instrument assignments. Save through a temporary file beside the destination. Mark a document saved only after the write succeeds. Keep autosave recovery separate from the user’s last saved file and offer recovery on reopen.

**Test as you go.** Round-trip each score fixture and compare the musical model, including stable IDs, pitch spelling, and time values. Test invalid files, newer schema versions, migration of at least one older fixture when the schema changes, save failure, interrupted writes, and recovery after a simulated crash. A failed save must leave the previous file readable and keep unsaved changes in memory.

**Progress.** Save, Save as, Open, and recovery are implemented. The editor also groups consecutive eighth notes within each beat and uses flags on isolated eighth notes. Beam geometry is derived from score content, so reopening a file and undoing an edit use the same beaming rules.

## 3. Engrave pages, export PDF, and print

Support line breaking between measures, system spacing, page margins, page numbers, and title text. Start with automatic wrapping and add explicit system or page breaks once the defaults are usable. Define paper size in physical units. Page zoom changes preview scale while the selected paper size controls page breaks. Put export and print behind the same paginated layout pipeline. Generate a vector PDF and make opening it in the OS print workflow the first printing implementation. Explore an in-app print dialog after the PDF path is reliable.

**Test as you go.** Freeze render-list fixtures for an empty score, a short piece, and a score long enough to span two pages. Assert page dimensions, page count, measure ordering, bounds, and glyph placement. Rasterize PDFs in visual regression checks with a pinned renderer. Manually compare preview, PDF, and printed copies on Letter and A4 at actual size, including the first and last measures of each page. Resolve a change that moves a measure to another page by checking its intended page-break behavior.

**Progress.** Page view supports keyboard and mouse entry with the same score and undo history as the continuous staff. Letter and A4 pagination uses points, wraps systems at barlines, and adds a first-page title and page numbers. Vector PDF export shares the page coordinates and engraving commands. On macOS, Print opens the exported PDF in Preview. An independent MuPDF test verifies both paper sizes and rasterized staff placement. A physical print comparison remains open.

## 4. Make playback dependable with a built-in instrument

The score-to-performance timeline is implemented in `src/playback.rs`. It retains each note's score position and ID, preserves silence, and converts tempo and note events to absolute sample frames at 44.1 and 48 kHz in offline tests. It uses the app's C4 spelling for MIDI middle C and defaults to 120 BPM when no opening tempo is supplied. [MIDI note numbering](https://midi.org/community/midi-specifications/midi-octave-and-note-numbering-standard)

The built-in instrument renders mono PCM from the frame timeline in `src/playback/instrument.rs`. It uses equal-tempered sine waves with an 8 ms attack and a 40 ms release. Tests cover same-pitch voice overlap, release during attack, silence, and identical output across block sizes at 44.1 and 48 kHz. [Pitch-to-frequency reference](https://www.cs.cmu.edu/~15322/book/ch04/01.html)

The output adapter in `src/playback/output.rs` renders interleaved f32 buffers at the requested device rate without allocation or locks in the callback. Simulated callbacks verify mono, stereo, and additional channels at 44.1 and 48 kHz. A Core Audio probe found no default output device in the development session, and Cargo could not fetch the uncached CPAL dependency because crates.io DNS resolution failed.

The headless transport in `src/playback/transport.rs` implements play, pause, and stop using the output frame clock. Pause preserves the next frame to render. Stop cancels queued attacks, lets sounding notes release, and rewinds. Tests verify exact resume, release across callback boundaries, and replay after the natural end.

The transport can seek by frame and start from a selected note, rest, or written position. A live seek releases outgoing voices and starts still-held notes at the destination with a fresh attack. Tests cover repeated seeks, overlapping notes, and selection after tempo changes.

In the headless transport, an edit notification cancels pending attacks and lets active voices release. The next play builds a replacement timeline at the existing output rate and can start from a selection in the edited score. Tests exercise score-edit and undo commands, rebuilding during the release tail, and rejection of stale playback after a failed rebuild.

The headless handoff in `src/playback/handoff.rs` delivers play, pause, stop, seek, selection, and invalidation commands in FIFO order. The queue holds 32 commands and reports when the controller needs to retry. The callback processes one batch per buffer and publishes its latest coherent transport state and position. Tests cover full queues, cursor wraparound, and concurrent delivery. [Rust atomic ordering](https://doc.rust-lang.org/std/sync/atomic/enum.Ordering.html)

The controller now prepares replacement performances at the output format and queues them in order with playback commands. The callback switches at a buffer boundary, lets outgoing notes release, and returns the old performance to the control thread for cleanup. Tests cover replacement under backpressure, stale preparations, and cleanup after disconnection.

The editor's Playback menu uses the controller in both views. In silent preview mode, window frames drive a simulated callback and refresh the time display. An edit, undo, redo, or score replacement invalidates the running performance. Integration tests exercise selection, pause and resume, and replay after edits or opening another file. [Iced window frames](https://docs.rs/iced/0.14.0/iced/window/fn.frames.html)

The macOS CPAL backend opens the default device at its reported sample rate and channel count and feeds the controller-driven callback. Speaker playback was confirmed on the user's Mac. The silent preview remains available from the menu. The playhead interpolates between written note slots in both views. Speaker mode estimates the audible frame from CPAL's output timestamps. Tests cover tempo changes, barlines, pause and resume, and simulated output delay. Hardware sync measurements and output-device changes remain open. [CPAL output timestamps](https://docs.rs/cpal/0.17.3/cpal/struct.OutputStreamTimestamp.html)

Placing or selecting a note plays a short pitch preview through the built-in instrument. The callback mixes it alongside score playback without moving the score clock. Tests cover pitch preview during playback, channel routing, and silent rests.

**Test as you go.** Render into memory in headless tests. Assert sample offsets at 44.1 and 48 kHz, boundaries between processing blocks, tempo changes, overlapping notes, and the release of active voices on stop and seek. Keep device tests manual initially. Exercise headphones, default-device changes, and a five-minute playback run while interacting with the editor. Log callback overruns so later plug-in tests can distinguish timing bugs from device pressure.

## 5. Add a horizontal view and video-style playback

Optional follow playback keeps the playhead visible in both views. Scrolling by hand suspends it until the user chooses Resume following. Both views highlight sounding notes using the same estimated frame as the playhead. Tests cover the transition between repeated pitches, rests, and pause and resume. [Iced scroll operations](https://docs.rs/iced/0.14.0/iced/widget/operation/fn.scroll_to.html)

Lay out one horizontal system per score, with parts stacked vertically and measures arranged in a single continuous timeline. Cache measure geometry and draw the visible range with a small margin. Derive both note highlights and playhead position from the same score-to-performance mapping. Provide play/pause, elapsed time, and follow playback. Allow manual scrolling to suspend follow mode until the user re-enables it. Start with a playhead that moves across the visible region, then pans smoothly as it approaches the right edge. The scrub control and presentation mode for screen recording are deferred.

Preserve the selected measure when switching between Page and Continuous views. For repeated sections, keep the written order on screen and let the cursor return to the earlier measure on a repeat. Consider an unfolded performance timeline only if repeat jumps interrupt the intended presentation. Treat video file export as a later feature. Use the offline audio render and deterministic frame positions to test frame/audio synchronization before choosing an encoder.

**Test as you go.** Feed the view a simulated transport clock. Check pause, seek, tempo changes, viewport resize, manual scroll, and follow resumption. Add repeat-jump fixtures when repeats arrive. On the development machine, measure redraw times for a 200-measure, four-staff fixture and aim for a 16.7 ms frame budget during playback at 60 Hz. Verify audio and cursor alignment with a visible click-track fixture and a screen recording.

## 6. Grow the notation and interchange in small slices

Add key and time signatures, multiple voices, chords, ties, beams, tuplets, slurs, dynamics, lyrics, and additional staves in slices. Each slice extends entry, engraving, file handling, and playback where relevant. Start with chords, ties, and a grand staff. Add transposing instruments when you can test written and sounding pitch independently. Implement simple repeats and repeat endings with a bounded traversal and a test for invalid repeat structures.

Add MusicXML 4.0 import/export after those core concepts are stable. Publish the supported subset and surface skipped elements with their measure locations. Compare musical semantics on round trips and check interoperability with another notation program. Keep the native project format for exact editor state and future plug-in settings. [W3C MusicXML 4.0 specification](https://www.w3.org/2021/06/musicxml40/)

**Test as you go.** Maintain a fixture for each feature in isolation and several real pieces with combinations that stress layout. Compare voice ordering, durations, pitches, ties, and repeat order across import, save, and playback. Add a regression fixture whenever a collision or semantic failure is fixed.

## 7. Host VST3 instruments

The first macOS VST3 implementation discovers installed bundles and assigns one to each track. It loads the first compatible instrument class, renders with its default settings before score playback, and mixes the rendered audio with built-in tracks. Playback falls back to the built-in sound if a bundle is missing or incompatible. The native file retains the assignment. Headless rendering with TAL-Pha was verified at 48 kHz. [VST3 module lifecycle](https://github.com/steinbergmedia/vst3_dev_portal/blob/main/src/pages/Technical%2BDocumentation/VST%2BModule%2BArchitecture/Index.md) · [Rust VST3 bindings](https://github.com/coupler-rs/vst3-rs)

After the built-in transport can play and render offline, run a small VST3 hosting prototype independently of the editor UI. Compare Rust bindings with a narrow native bridge to the Steinberg SDK. Pick one format and platform first, starting with a native-architecture VST3 instrument on the development Mac. Track tested plug-in versions, host architectures, and sample rates before promising compatibility. Review SDK, asset, and reference plug-in redistribution terms before packaging. [Steinberg VST3 API documentation](https://steinbergmedia.github.io/vst3_dev_portal/pages/Technical%2BDocumentation/API%2BDocumentation/Index.html) · [Steinberg VST3 SDK](https://github.com/steinbergmedia/vst3sdk)

1. **Host one instrument.** Instantiate a known reference instrument, negotiate buses and sample format, pass note events at offsets within each audio block, and provide the relevant tempo and transport context. Render a known phrase offline before enabling live device playback.
2. **Route parts and restore sounds.** Add a per-part instrument assignment and basic mixer controls. Persist the plug-in class identity and opaque state. On a machine without the plug-in, keep the assignment and its state available for later restoration, and offer playback through the built-in instrument.
3. **Discover safely and handle failures.** Scan in a separate process with timeouts and cache identifying metadata. Demonstrate that a bad scan leaves the editor available. Runtime hosting has a separate failure boundary. Prototype an audio worker process and measure IPC latency and recovery before claiming runtime crash isolation. Keep the first in-process host experimental if that boundary is missing.
4. **Expand compatibility.** The macOS host embeds a native VST3 editor per track. The next fresh playback uses its current sound. Persist plug-in state, then add latency compensation and offline bounce as separate slices. Validate each addition against the supported plug-in matrix. Add effects and additional operating systems after instrument hosting is stable.

**Test as you go.** Exercise a portable reference instrument or controlled test plug-in for note offsets, bus negotiation, state recall, silence after stop, and offline output. Test incompatible architecture, missing and moved plug-ins, scan timeout, crash recovery at the boundary actually implemented, sample-rate changes, and multiple instances. Run commercial plug-in checks manually on licensed installations. Log callback overruns and record the tested device and buffer configuration with each run.

## Verification cadence

- **Every change.** Run `cargo fmt --check`, `cargo clippy --all-targets`, and `cargo test --locked`. Add platform-independent tests for score rules, editing, layout, and performance timing. Prefer exact assertions on semantics and coordinates to screenshots for these tests.
- **Every milestone.** Run the release gate against the same reference projects. Keep visual baselines for representative pages and record the keyboard-entry task, print check, or playback check that changed. Start with macOS and add platform CI when the app has an explicit support target.
- **Before distributing builds.** Open files from the previous release, exercise save/recovery, print a two-page score, verify playback with built-in audio, and run the supported plug-in matrix when hosting is enabled. Record renderer, machine, OS, audio buffer, and fixture size for performance results.

## First implementation backlog

1. Add score types and deterministic fixtures for one measure and two measures.
2. Draw the first staff with Leland and connect note hit regions to Iced messages.
3. Implement a transactional insert-note command, then give mouse and keyboard entry the same command.
4. Add duration and rest controls, measure-boundary feedback, and undo/redo.
5. Complete the eight-bar entry task and resolve the friction it exposes before expanding the score model.
