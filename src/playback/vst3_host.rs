//! Native macOS VST3 instrument rendering off the device callback.

use std::cell::RefCell;
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr;

use core_foundation::base::TCFType;
use core_foundation::bundle::{CFBundle, CFBundleLoadExecutable, CFBundleRef};
use core_foundation::string::CFString;
use core_foundation::url::CFURL;
use vst3::Steinberg::Vst::{
    AudioBusBuffers, AudioBusBuffers__type0,
    BusDirections_::{kInput, kOutput},
    BusInfo,
    BusTypes_::kMain,
    Event, Event_, Event__type0, IAudioProcessor, IAudioProcessorTrait, IComponent,
    IComponentTrait, IEventList, IEventListTrait, IHostApplication, IHostApplicationTrait,
    MediaTypes_::{kAudio, kEvent},
    NoteOffEvent, NoteOnEvent, ProcessContext,
    ProcessContext_::StatesAndFlags_::{
        kPlaying, kProjectTimeMusicValid, kTempoValid, kTimeSigValid,
    },
    ProcessData,
    ProcessModes_::{kOffline, kRealtime},
    ProcessSetup,
    SpeakerArr::kStereo,
    String128,
    SymbolicSampleSizes_::kSample32,
};
use vst3::Steinberg::{
    FUnknown, IPluginBaseTrait, IPluginFactory, IPluginFactory3, IPluginFactory3Trait,
    IPluginFactoryTrait, PClassInfo, TUID, kInvalidArgument, kNotImplemented, kResultOk,
};
use vst3::{Class, ComPtr, ComWrapper, Interface};

use super::{FrameEvent, FrameTimeline, PlaybackEvent, PlaybackNote};

mod editor;
pub use editor::InstrumentEditor;

const BLOCK: usize = 256;

pub fn installed_bundles() -> Vec<String> {
    let mut roots = vec![PathBuf::from("/Library/Audio/Plug-Ins/VST3")];
    if let Some(home) = std::env::home_dir() {
        roots.push(home.join("Library/Audio/Plug-Ins/VST3"));
    }
    let mut bundles = Vec::new();
    for root in roots {
        visit(&root, &mut bundles);
    }
    bundles.sort();
    bundles
}

fn visit(directory: &Path, found: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|value| value.eq_ignore_ascii_case("vst3"))
        {
            if path.is_dir()
                && let Ok(path) = path.into_os_string().into_string()
            {
                found.push(path);
            }
        } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            visit(&path, found);
        }
    }
}

struct Bundle {
    _handle: CFBundle,
    exit: unsafe extern "C" fn() -> bool,
}

impl Bundle {
    fn open(path: &Path) -> Result<(Self, ComPtr<IPluginFactory>), &'static str> {
        let url = CFURL::from_path(path, true).ok_or("Invalid bundle path.")?;
        let handle = CFBundle::new(url).ok_or("Invalid VST3 bundle.")?;

        // The VST3 macOS module API defines the signatures of these exports
        // and requires bundleEntry to run before GetPluginFactory.
        unsafe {
            if CFBundleLoadExecutable(handle.as_concrete_TypeRef()) == 0 {
                return Err("Could not load the bundle for this Mac.");
            }
            let entry = handle.function_pointer_for_name(CFString::new("bundleEntry"));
            let exit = handle.function_pointer_for_name(CFString::new("bundleExit"));
            let factory = handle.function_pointer_for_name(CFString::new("GetPluginFactory"));
            if entry.is_null() || exit.is_null() || factory.is_null() {
                return Err("Missing VST3 module entry points.");
            }
            let entry: unsafe extern "C" fn(CFBundleRef) -> bool = std::mem::transmute(entry);
            let exit: unsafe extern "C" fn() -> bool = std::mem::transmute(exit);
            let factory: unsafe extern "C" fn() -> *mut IPluginFactory =
                std::mem::transmute(factory);
            if !entry(handle.as_concrete_TypeRef()) {
                return Err("The VST3 bundle rejected initialization.");
            }
            let bundle = Self {
                _handle: handle,
                exit,
            };
            let factory =
                ComPtr::from_raw(factory()).ok_or("The VST3 bundle returned no factory.")?;
            Ok((bundle, factory))
        }
    }
}

impl Drop for Bundle {
    fn drop(&mut self) {
        // SAFETY: this bundle successfully entered and COM objects are gone.
        unsafe { (self.exit)() };
    }
}

struct Host;

impl Class for Host {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for Host {
    unsafe fn getName(&self, name: *mut String128) -> i32 {
        if name.is_null() {
            return kInvalidArgument;
        }
        let mut text = [0; 128];
        for (destination, unit) in text.iter_mut().zip("Notation".encode_utf16()) {
            *destination = unit;
        }
        // SAFETY: VST3 supplies a writable String128.
        unsafe { name.write(text) };
        kResultOk
    }

    unsafe fn createInstance(&self, _: *mut TUID, _: *mut TUID, output: *mut *mut c_void) -> i32 {
        if !output.is_null() {
            // SAFETY: a non-null VST3 output argument points to a writable pointer.
            unsafe { output.write(ptr::null_mut()) };
        }
        kNotImplemented
    }
}

struct InputEvents(RefCell<Vec<Event>>);

impl Class for InputEvents {
    type Interfaces = (IEventList,);
}

impl IEventListTrait for InputEvents {
    unsafe fn getEventCount(&self) -> i32 {
        self.0.borrow().len() as i32
    }

    unsafe fn getEvent(&self, index: i32, output: *mut Event) -> i32 {
        if let Some(&event) = self
            .0
            .borrow()
            .get(index as usize)
            .filter(|_| !output.is_null())
        {
            // SAFETY: VST3 supplies a writable Event for a valid index.
            unsafe { output.write(event) };
            kResultOk
        } else {
            kInvalidArgument
        }
    }

    unsafe fn addEvent(&self, _: *mut Event) -> i32 {
        kNotImplemented
    }
}

struct Component {
    ptr: ComPtr<IComponent>,
    active: bool,
}

impl Drop for Component {
    fn drop(&mut self) {
        // SAFETY: initialized components remain alive until after termination.
        unsafe {
            if self.active {
                self.ptr.setActive(0);
            }
            self.ptr.terminate();
        }
    }
}

struct Processor {
    processor: ComPtr<IAudioProcessor>,
    component: Component,
    factory: ComPtr<IPluginFactory>,
    host: ComWrapper<Host>,
    _bundle: Bundle,
    input_channels: Vec<usize>,
    output_channels: Vec<usize>,
    main_output: usize,
    process_mode: i32,
    rate: f64,
    processing: bool,
}

impl Processor {
    fn open(path: &Path) -> Result<Self, &'static str> {
        let (bundle, factory) = Bundle::open(path)?;
        let host = ComWrapper::new(Host);
        let mut reason = "No instrument with an event input and an audio output was found.";
        // SAFETY: the factory and host own live COM references. Each component
        // is initialized before bus negotiation and terminated before unloading.
        unsafe {
            let host_interface = host.as_com_ref::<FUnknown>().expect("host is a COM object");
            if let Some(factory3) = factory.cast::<IPluginFactory3>() {
                factory3.setHostContext(host_interface.as_ptr());
            }
            for index in 0..factory.countClasses() {
                let mut info: PClassInfo = std::mem::zeroed();
                if factory.getClassInfo(index, &mut info) != kResultOk
                    || !info
                        .category
                        .iter()
                        .copied()
                        .take_while(|&c| c != 0)
                        .map(|c| c as u8)
                        .eq(b"Audio Module Class".iter().copied())
                {
                    continue;
                }
                let mut raw = ptr::null_mut();
                if factory.createInstance(
                    info.cid.as_ptr(),
                    IComponent::IID.as_ptr().cast(),
                    &mut raw,
                ) != kResultOk
                {
                    reason = "The VST3 factory declined to create its instrument.";
                    continue;
                }
                let Some(ptr) = ComPtr::<IComponent>::from_raw(raw.cast()) else {
                    continue;
                };
                if ptr.initialize(host_interface.as_ptr()) != kResultOk {
                    reason = "The VST3 instrument could not initialize.";
                    continue;
                }
                let component = Component { ptr, active: false };
                let Some(processor) = component.ptr.cast::<IAudioProcessor>() else {
                    continue;
                };
                if component.ptr.getBusCount(kEvent as i32, kInput as i32) < 1
                    || component.ptr.getBusCount(kAudio as i32, kOutput as i32) < 1
                {
                    continue;
                }
                return Ok(Self {
                    processor,
                    component,
                    host,
                    factory,
                    _bundle: bundle,
                    input_channels: Vec::new(),
                    output_channels: Vec::new(),
                    main_output: 0,
                    process_mode: kOffline as i32,
                    rate: 0.0,
                    processing: false,
                });
            }
        }
        Err(reason)
    }

    fn deactivate(&mut self) {
        // SAFETY: the component remains initialized while processing stops.
        unsafe {
            if self.processing {
                self.processor.setProcessing(0);
                self.processing = false;
            }
            if self.component.active {
                self.component.ptr.setActive(0);
                self.component.active = false;
            }
        }
    }

    fn activate(&mut self, rate: f64) -> Result<(), &'static str> {
        if self.processing && self.rate == rate {
            return Ok(());
        }
        self.deactivate();
        (self.input_channels, self.output_channels, self.main_output) =
            configure_buses(&self.component.ptr, &self.processor)?;
        // SAFETY: setup precedes activation. Offline mode is preferred,
        // with real-time format negotiation for instruments that require it.
        unsafe {
            if self.processor.canProcessSampleSize(kSample32 as i32) != kResultOk {
                return Err("The VST3 instrument does not accept 32-bit audio.");
            }
            for mode in [kOffline, kRealtime] {
                let mut setup = ProcessSetup {
                    processMode: mode as i32,
                    symbolicSampleSize: kSample32 as i32,
                    maxSamplesPerBlock: BLOCK as i32,
                    sampleRate: rate,
                };
                if self.processor.setupProcessing(&mut setup) != kResultOk
                    || self.component.ptr.setActive(1) != kResultOk
                {
                    continue;
                }
                self.component.active = true;
                let result = self.processor.setProcessing(1);
                if result == kResultOk || result == kNotImplemented {
                    self.rate = rate;
                    self.process_mode = mode as i32;
                    self.processing = true;
                    return Ok(());
                }
                self.deactivate();
            }
        }
        Err("The VST3 instrument rejected the playback sample rate or processing mode.")
    }

    fn render(
        &mut self,
        timeline: &FrameTimeline,
        track: usize,
        parameters: Option<&editor::ParameterChanges>,
    ) -> Result<Vec<f32>, &'static str> {
        let rate = timeline.sample_rate().get();
        self.activate(f64::from(rate))?;
        let result = self.render_active(timeline, track, parameters);
        self.deactivate();
        result
    }

    fn render_active(
        &self,
        timeline: &FrameTimeline,
        track: usize,
        parameters: Option<&editor::ParameterChanges>,
    ) -> Result<Vec<f32>, &'static str> {
        let rate = timeline.sample_rate().get();
        let events: Vec<_> = timeline
            .events()
            .iter()
            .filter(|event| match event.event {
                PlaybackEvent::NoteOn(note) | PlaybackEvent::NoteOff(note) => note.track == track,
                PlaybackEvent::Tempo(_) => false,
            })
            .copied()
            .collect();
        let Some(last) = events.last() else {
            return Ok(Vec::new());
        };
        // Plug-ins may report an infinite tail. A bounded render also maintains
        // room for instruments which report zero despite their note release.
        let tail = unsafe { self.processor.getTailSamples() }.clamp(rate / 3, rate * 2);
        let end = usize::try_from(last.frame.saturating_add(u64::from(tail)))
            .map_err(|_| "This score exceeds the VST3 render range.")?;
        let mut samples = Vec::new();
        samples
            .try_reserve_exact(end)
            .map_err(|_| "Not enough memory to render this VST3 track.")?;
        let event_list = ComWrapper::new(InputEvents(RefCell::new(Vec::new())));
        let events_ptr = event_list
            .as_com_ref::<IEventList>()
            .expect("input event list")
            .as_ptr();
        let mut inputs = BufferBank::new(&self.input_channels);
        let mut outputs = BufferBank::new(&self.output_channels);
        let mut next = 0;
        for frame in (0..end).step_by(BLOCK) {
            let count = (end - frame).min(BLOCK);
            let mut input = event_list.0.borrow_mut();
            input.clear();
            while next < events.len() && events[next].frame < (frame + count) as u64 {
                input.push(note_event(events[next], frame, timeline));
                next += 1;
            }
            drop(input);

            inputs.clear(true);
            outputs.clear(false);
            let (quarters, tempo) = timeline.musical_context(frame as u64);
            // SAFETY: ProcessContext is a numeric C struct without invalid
            // bit patterns; fields without validity flags are ignored.
            let mut context: ProcessContext = unsafe { std::mem::zeroed() };
            context.state = kPlaying | kTempoValid | kProjectTimeMusicValid | kTimeSigValid;
            context.sampleRate = f64::from(rate);
            context.projectTimeSamples = frame as i64;
            context.projectTimeMusic = quarters;
            context.tempo = tempo;
            context.timeSigNumerator = 4;
            context.timeSigDenominator = 4;
            let mut data = ProcessData {
                processMode: self.process_mode,
                symbolicSampleSize: kSample32 as i32,
                numSamples: count as i32,
                numInputs: inputs.busses.len() as i32,
                numOutputs: outputs.busses.len() as i32,
                inputs: if inputs.busses.is_empty() {
                    ptr::null_mut()
                } else {
                    inputs.busses.as_mut_ptr()
                },
                outputs: outputs.busses.as_mut_ptr(),
                inputParameterChanges: parameters
                    .filter(|_| frame == 0)
                    .map_or(ptr::null_mut(), editor::ParameterChanges::as_ptr),
                outputParameterChanges: ptr::null_mut(),
                inputEvents: events_ptr,
                outputEvents: ptr::null_mut(),
                processContext: &mut context,
            };
            // SAFETY: buffers, event list and context live through the call;
            // the active processor was configured for this format and block size.
            if unsafe { self.processor.process(&mut data) } != kResultOk {
                return Err("The plug-in could not render this score.");
            }
            let main = &outputs.samples[self.main_output];
            for index in 0..count {
                let sample =
                    main.iter().map(|channel| channel[index]).sum::<f32>() / main.len() as f32;
                // Avoid a click if the processor reports an infinite tail.
                let fade = (end - frame - index) as f32 / (rate / 100).max(1) as f32;
                samples.push(if sample.is_finite() {
                    sample * fade.min(1.0)
                } else {
                    0.0
                });
            }
        }
        Ok(samples)
    }
}

impl Drop for Processor {
    fn drop(&mut self) {
        self.deactivate();
    }
}

/// Collect the declared channel arrangements, preferring stereo on the main
/// output. Instruments may receive silence on audio inputs and expose extra
/// outputs while the score mixer reads just the main bus.
fn configure_buses(
    component: &ComPtr<IComponent>,
    processor: &ComPtr<IAudioProcessor>,
) -> Result<(Vec<usize>, Vec<usize>, usize), &'static str> {
    let audio = kAudio as i32;
    let bus_info = |direction| {
        // SAFETY: the component has initialized. BusInfo is a C value
        // structure, and each bus index is within the advertised range.
        unsafe {
            let count = component.getBusCount(audio, direction);
            (0..count)
                .map(|index| {
                    let mut info: BusInfo = std::mem::zeroed();
                    let mut arrangement = 0;
                    if component.getBusInfo(audio, direction, index, &mut info) != kResultOk {
                        return Err("The VST3 instrument did not describe its audio buses.");
                    }
                    let described = processor.getBusArrangement(direction, index, &mut arrangement)
                        == kResultOk;
                    Ok((info, described.then_some(arrangement)))
                })
                .collect::<Result<Vec<_>, _>>()
        }
    };
    let input = bus_info(kInput as i32)?;
    let output = bus_info(kOutput as i32)?;
    let main = output
        .iter()
        .position(|(info, _)| info.busType == kMain as i32)
        .unwrap_or(0);
    let arrangements = |buses: &[(BusInfo, Option<u64>)]| -> Option<Vec<u64>> {
        buses.iter().map(|(_, arrangement)| *arrangement).collect()
    };
    // SAFETY: the layout arrays match the advertised bus counts, and all
    // activation indices refer to those buses. An instrument may keep its
    // own layout, so the actual buffer size comes from the post-setup query.
    unsafe {
        if let (Some(mut inputs), Some(mut outputs)) = (arrangements(&input), arrangements(&output))
        {
            outputs[main] = kStereo;
            processor.setBusArrangements(
                inputs.as_mut_ptr(),
                inputs.len() as i32,
                outputs.as_mut_ptr(),
                outputs.len() as i32,
            );
        }
        let event = component.activateBus(kEvent as i32, kInput as i32, 0, 1);
        let output = component.activateBus(audio, kOutput as i32, main as i32, 1);
        if [event, output]
            .iter()
            .any(|&result| result != kResultOk && result != kNotImplemented)
        {
            return Err("The VST3 instrument could not activate its note input or main output.");
        }
    }
    let channel_counts = |direction| -> Result<Vec<usize>, &'static str> {
        bus_info(direction)?
            .into_iter()
            .map(|(info, _)| {
                usize::try_from(info.channelCount)
                    .ok()
                    .filter(|&count| count <= 64)
                    .ok_or("The VST3 instrument reported an invalid channel count.")
            })
            .collect()
    };
    let input = channel_counts(kInput as i32)?;
    let output = channel_counts(kOutput as i32)?;
    if output.get(main).copied().unwrap_or(0) == 0 {
        return Err("The VST3 instrument has no channels on its main audio output.");
    }
    Ok((input, output, main))
}

struct BufferBank {
    samples: Vec<Vec<[f32; BLOCK]>>,
    pointers: Vec<Vec<*mut f32>>,
    busses: Vec<AudioBusBuffers>,
}

impl BufferBank {
    fn new(channels: &[usize]) -> Self {
        let mut samples: Vec<_> = channels
            .iter()
            .map(|&count| vec![[0.0; BLOCK]; count])
            .collect();
        let mut pointers: Vec<Vec<_>> = samples
            .iter_mut()
            .map(|bus| bus.iter_mut().map(|channel| channel.as_mut_ptr()).collect())
            .collect();
        let busses = pointers
            .iter_mut()
            .map(|bus| AudioBusBuffers {
                numChannels: bus.len() as i32,
                silenceFlags: 0,
                __field0: AudioBusBuffers__type0 {
                    channelBuffers32: if bus.is_empty() {
                        ptr::null_mut()
                    } else {
                        bus.as_mut_ptr()
                    },
                },
            })
            .collect();
        // Each buffer and pointer array retains its allocation across calls.
        Self {
            samples,
            pointers,
            busses,
        }
    }

    fn clear(&mut self, silent: bool) {
        for ((bus, buffer), pointers) in self
            .busses
            .iter_mut()
            .zip(&mut self.samples)
            .zip(&mut self.pointers)
        {
            buffer.fill([0.0; BLOCK]);
            for (pointer, channel) in pointers.iter_mut().zip(buffer.iter_mut()) {
                *pointer = channel.as_mut_ptr();
            }
            bus.silenceFlags = if silent {
                u64::MAX
                    .checked_shr((64 - buffer.len()) as u32)
                    .unwrap_or(0)
            } else {
                0
            };
        }
    }
}

fn note_event(event: FrameEvent, block_start: usize, timeline: &FrameTimeline) -> Event {
    let (event_type, payload) = match event.event {
        PlaybackEvent::NoteOn(note) => (
            Event_::EventTypes_::kNoteOnEvent,
            Event__type0 {
                noteOn: NoteOnEvent {
                    channel: 0,
                    pitch: i16::from(note.midi_key),
                    tuning: 0.0,
                    velocity: note
                        .dynamic
                        .map_or(0.75, |dynamic| f32::from(dynamic.velocity()) / 127.0),
                    length: 0,
                    noteId: note_id(note),
                },
            },
        ),
        PlaybackEvent::NoteOff(note) => (
            Event_::EventTypes_::kNoteOffEvent,
            Event__type0 {
                noteOff: NoteOffEvent {
                    channel: 0,
                    pitch: i16::from(note.midi_key),
                    velocity: 0.0,
                    noteId: note_id(note),
                    tuning: 0.0,
                },
            },
        ),
        PlaybackEvent::Tempo(_) => unreachable!("only scheduled notes reach the event list"),
    };
    Event {
        busIndex: 0,
        sampleOffset: (event.frame - block_start as u64) as i32,
        ppqPosition: timeline.musical_context(event.frame).0,
        flags: 0,
        r#type: event_type as u16,
        __field0: payload,
    }
}

fn note_id(note: PlaybackNote) -> i32 {
    // A track is monophonic, and every off precedes the next on.
    i32::from(note.midi_key)
}

pub fn render_track(
    path: &str,
    timeline: &FrameTimeline,
    track: usize,
) -> Result<Vec<f32>, &'static str> {
    let mut processor = Processor::open(Path::new(path))?;
    processor.render(timeline, track, None)
}

#[cfg(test)]
mod tests {
    use std::num::{NonZeroU16, NonZeroU32};

    use super::*;
    use crate::edit::{InsertEvent, ScorePosition};
    use crate::playback::Timeline;
    use crate::playback::handoff::playback_channel;
    use crate::playback::transport::Transport;
    use crate::score::{Duration, EventKind, Instrument, Pitch, Score, Track};

    fn render_mixed(score: &Score) -> (Vec<f32>, Vec<String>) {
        let rate = NonZeroU32::new(48_000).unwrap();
        let timeline = Timeline::from_score(score, &[]).unwrap();
        let transport = Transport::new(&timeline, rate, NonZeroU16::MIN).unwrap();
        let (mut controller, mut callback) = playback_channel(transport);
        controller.enable_vst3();
        let prepared = controller.prepare_score(score, &[], None).unwrap().unwrap();
        controller.try_play_prepared(prepared).unwrap();
        let mut output = vec![0.0; rate.get() as usize];
        assert_eq!(callback.render_interleaved(&mut output), output.len());
        (output, controller.instrument_warnings().to_vec())
    }

    #[test]
    fn multi_bus_audio_buffers_preserve_channel_counts_and_silent_inputs() {
        let mut inputs = BufferBank::new(&[0, 5]);
        inputs.clear(true);
        assert_eq!(inputs.busses[0].numChannels, 0);
        assert_eq!(inputs.busses[0].silenceFlags, 0);
        assert_eq!(inputs.busses[1].numChannels, 5);
        assert_eq!(inputs.busses[1].silenceFlags, 0b1_1111);
        let mut outputs = BufferBank::new(&[5, 2]);
        outputs.clear(false);
        // SAFETY: both buses own BLOCK samples per declared channel.
        unsafe {
            assert!(inputs.busses[0].__field0.channelBuffers32.is_null());
            let second_bus = outputs.busses[1].__field0.channelBuffers32;
            second_bus.add(1).read().add(7).write(0.5);
        }
        assert_eq!(outputs.samples[1][1][7], 0.5);
        assert_eq!(outputs.samples[0][1][7], 0.0);
    }

    #[test]
    fn unavailable_vst_uses_the_built_in_instrument_and_reports_its_track() {
        let mut score = Score::example();
        let (built_in, _) = render_mixed(&score);
        score.tracks[0].instrument = Instrument::Vst3("/missing/Notation test.vst3".into());
        let (fallback, warnings) = render_mixed(&score);
        assert_eq!(fallback, built_in);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("Track 1"));
    }

    #[test]
    #[ignore = "requires NOTATION_TEST_VST3 to point to an installed VST3 instrument"]
    fn installed_instrument_renders_score_notes_without_an_audio_device() {
        let path = std::env::var("NOTATION_TEST_VST3").expect("choose an installed instrument");
        assert!(
            installed_bundles().contains(&path),
            "bundle must be in a VST3 install folder"
        );
        let mut score = Score::example();
        score.tracks[0].instrument = Instrument::Vst3(path);
        let (vst_only, warnings) = render_mixed(&score);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(vst_only.iter().all(|sample| sample.is_finite()));
        assert!(vst_only.iter().any(|sample| sample.abs() > 0.0001));

        score.tracks.push(Track::empty(score.measure_count()));
        InsertEvent {
            position: ScorePosition {
                measure: 0,
                slot: 2,
            },
            kind: EventKind::Note(Pitch::E4),
            duration: Duration::Quarter,
        }
        .apply_to(&mut score, 1)
        .unwrap();
        let (mixed, warnings) = render_mixed(&score);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_ne!(mixed, vst_only);
        score.tracks[0].instrument = Instrument::BuiltIn;
        let (built_in, _) = render_mixed(&score);
        assert_ne!(mixed, built_in);
    }
}
