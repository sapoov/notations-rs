//! Embed the vendor's IPlugView in a native macOS window.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::ptr;

use objc2::rc::Retained;
use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowStyleMask};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString};
use vst3::Steinberg::Vst::{
    IComponentHandler, IComponentHandlerTrait, IComponentTrait, IConnectionPoint,
    IConnectionPointTrait, IEditController, IEditControllerTrait, IParamValueQueue,
    IParamValueQueueTrait, IParameterChanges, IParameterChangesTrait, ParamID, ParamValue,
    ParameterInfo, ParameterInfo_::ParameterFlags_::kIsReadOnly,
    RestartFlags_::kParamValuesChanged, ViewType::kEditor,
};
use vst3::Steinberg::{
    FUnknown, IBStream,
    IBStream_::IStreamSeekMode_::{kIBSeekCur, kIBSeekEnd, kIBSeekSet},
    IBStreamTrait, IPlugFrame, IPlugFrameTrait, IPlugView, IPlugViewTrait, IPluginBaseTrait,
    IPluginFactoryTrait, ViewRect, kInvalidArgument, kNotImplemented, kPlatformTypeNSView,
    kResultFalse, kResultOk,
};
use vst3::{Class, ComPtr, ComRef, ComWrapper, Interface};

use super::{FrameTimeline, Processor, installed_bundles};

/// A track's retained controller and DSP instance. AppKit and the plug-in
/// controller stay on the main thread. Only PCM is handed to the audio device.
pub struct InstrumentEditor {
    window: EditorWindow,
    controller: Controller,
    instrument: Processor,
}

impl InstrumentEditor {
    pub fn open(path: &str, title: &str) -> Result<Self, &'static str> {
        let main = MainThreadMarker::new().ok_or("Open the plug-in editor on the main thread.")?;
        if !installed_bundles().iter().any(|bundle| bundle == path) {
            return Err("The VST3 bundle is missing from the installed plug-ins.");
        }
        let instrument = Processor::open(Path::new(path))?;
        let controller = Controller::new(&instrument)?;
        let window = EditorWindow::open(main, title, &controller.ptr)?;
        Ok(Self {
            window,
            controller,
            instrument,
        })
    }

    pub fn show(&self) {
        self.window.window.makeKeyAndOrderFront(None);
    }

    pub fn render(
        &mut self,
        timeline: &FrameTimeline,
        track: usize,
    ) -> Result<Vec<f32>, &'static str> {
        let changes = self.controller.changes();
        self.instrument.render(timeline, track, Some(&changes))
    }
}

struct EditorWindow {
    view: ComPtr<IPlugView>,
    window: Retained<NSWindow>,
    _frame: ComWrapper<PlugFrame>,
}

impl EditorWindow {
    fn open(
        main: MainThreadMarker,
        title: &str,
        controller: &ComPtr<IEditController>,
    ) -> Result<Self, &'static str> {
        // SAFETY: all VST UI calls and all AppKit objects live on the main
        // thread. The frame and the parent view outlive the attached view.
        unsafe {
            let view = ComPtr::from_raw(controller.createView(kEditor))
                .ok_or("This VST3 instrument does not provide an editor.")?;
            if view.isPlatformTypeSupported(kPlatformTypeNSView) != kResultOk {
                return Err("This VST3 editor does not support a macOS NSView.");
            }
            let mut rect = ViewRect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if view.getSize(&mut rect) != kResultOk {
                return Err("The VST3 editor did not report a window size.");
            }
            let size = view_size(rect).ok_or("The VST3 editor returned an invalid size.")?;
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                main.alloc(),
                NSRect::new(NSPoint::ZERO, size),
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Miniaturizable,
                NSBackingStoreType::NSBackingStoreBuffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window.setTitle(&NSString::from_str(title));
            window.center();
            let parent = window
                .contentView()
                .ok_or("Could not create the plug-in host view.")?;
            let frame = ComWrapper::new(PlugFrame {
                window: window.clone(),
                resizing: Cell::new(false),
            });
            let frame_ptr = frame
                .as_com_ref::<IPlugFrame>()
                .expect("plug frame")
                .as_ptr();
            view.setFrame(frame_ptr);
            if view.attached(
                Retained::as_ptr(&parent).cast_mut().cast(),
                kPlatformTypeNSView,
            ) != kResultOk
            {
                view.setFrame(ptr::null_mut());
                return Err("The VST3 editor could not attach to its window.");
            }
            window.makeKeyAndOrderFront(None);
            Ok(Self {
                view,
                window,
                _frame: frame,
            })
        }
    }
}

impl Drop for EditorWindow {
    fn drop(&mut self) {
        // SAFETY: detach the vendor view before releasing the AppKit parent
        // and clear the plug-in's reference to the host frame.
        unsafe {
            self.view.removed();
            self.view.setFrame(ptr::null_mut());
        }
        self.window.close();
    }
}

struct PlugFrame {
    window: Retained<NSWindow>,
    resizing: Cell<bool>,
}

impl Class for PlugFrame {
    type Interfaces = (IPlugFrame,);
}

impl IPlugFrameTrait for PlugFrame {
    unsafe fn resizeView(&self, view: *mut IPlugView, new_size: *mut ViewRect) -> i32 {
        // SAFETY: the plug-in supplies its live view and a readable rectangle
        // for the duration of the synchronous resize callback.
        let (Some(view), Some(rect)) = (unsafe { ComRef::from_raw(view) }, unsafe {
            new_size.as_ref()
        }) else {
            return kInvalidArgument;
        };
        let Some(size) = view_size(*rect) else {
            return kInvalidArgument;
        };
        if MainThreadMarker::new().is_none() {
            return kResultFalse;
        }
        if self.resizing.replace(true) {
            return kResultOk;
        }
        self.window.setContentSize(size);
        // SAFETY: the rectangle remains valid until resizeView returns.
        let result = unsafe { view.onSize(new_size) };
        self.resizing.set(false);
        result
    }
}

fn view_size(rect: ViewRect) -> Option<NSSize> {
    let width = rect.right.checked_sub(rect.left)?;
    let height = rect.bottom.checked_sub(rect.top)?;
    (width > 0 && height > 0).then(|| NSSize::new(f64::from(width), f64::from(height)))
}

struct Controller {
    ptr: ComPtr<IEditController>,
    handler: ComWrapper<ComponentHandler>,
    connections: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
    separate: bool,
}

impl Controller {
    fn new(instrument: &Processor) -> Result<Self, &'static str> {
        let component = &instrument.component.ptr;
        // SAFETY: COM objects are live and initialized before exchanging
        // state. A combined controller has already been initialized.
        unsafe {
            let (ptr, separate) = if let Some(controller) = component.cast::<IEditController>() {
                (controller, false)
            } else {
                let mut id = [0; 16];
                if component.getControllerClassId(&mut id) != kResultOk {
                    return Err("This VST3 instrument does not provide an edit controller.");
                }
                let mut raw = ptr::null_mut();
                let result = instrument.factory.createInstance(
                    id.as_ptr(),
                    IEditController::IID.as_ptr().cast(),
                    &mut raw,
                );
                let controller = ComPtr::<IEditController>::from_raw(raw.cast())
                    .filter(|_| result == kResultOk)
                    .ok_or("The VST3 edit controller could not be created.")?;
                let host = instrument
                    .host
                    .as_com_ref::<FUnknown>()
                    .expect("host context");
                if controller.initialize(host.as_ptr()) != kResultOk {
                    return Err("The VST3 edit controller could not initialize.");
                }
                (controller, true)
            };
            let handler = ComWrapper::new(ComponentHandler::default());
            let handler_ptr = handler
                .as_com_ref::<IComponentHandler>()
                .expect("component handler");
            ptr.setComponentHandler(handler_ptr.as_ptr());
            let connections = if separate {
                component
                    .cast::<IConnectionPoint>()
                    .zip(ptr.cast::<IConnectionPoint>())
            } else {
                None
            };
            if let Some((processor, editor)) = &connections {
                processor.connect(editor.as_ptr());
                editor.connect(processor.as_ptr());
            }
            if separate {
                let state = ComWrapper::new(StateStream::default());
                let stream = state.as_com_ref::<IBStream>().expect("memory stream");
                if component.getState(stream.as_ptr()) == kResultOk {
                    state.0.borrow_mut().set_position(0);
                    ptr.setComponentState(stream.as_ptr());
                }
            }
            Ok(Self {
                ptr,
                handler,
                connections,
                separate,
            })
        }
    }

    fn changes(&self) -> ParameterChanges {
        // SAFETY: the edit controller lives on this main thread, and
        // ParameterInfo is a C value type filled by the plug-in.
        if self.handler.read_params.replace(false) {
            let mut values = Vec::new();
            unsafe {
                for index in 0..self.ptr.getParameterCount() {
                    let mut info: ParameterInfo = std::mem::zeroed();
                    if self.ptr.getParameterInfo(index, &mut info) == kResultOk
                        && info.flags & kIsReadOnly == 0
                    {
                        let value = self.ptr.getParamNormalized(info.id);
                        if (0.0..=1.0).contains(&value) {
                            values.push((info.id, value));
                        }
                    }
                }
            }
            self.handler.values.borrow_mut().extend(values);
        }
        ParameterChanges::new(&self.handler.values.borrow())
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        // SAFETY: disconnect each direction before either side is destroyed,
        // and only terminate an independently initialized controller here.
        unsafe {
            self.ptr.setComponentHandler(ptr::null_mut());
            if let Some((processor, editor)) = self.connections.take() {
                editor.disconnect(processor.as_ptr());
                processor.disconnect(editor.as_ptr());
            }
            if self.separate {
                self.ptr.terminate();
            }
        }
    }
}

#[derive(Default)]
struct ComponentHandler {
    values: RefCell<BTreeMap<ParamID, ParamValue>>,
    read_params: Cell<bool>,
}

impl Class for ComponentHandler {
    type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for ComponentHandler {
    unsafe fn beginEdit(&self, _: ParamID) -> i32 {
        kResultOk
    }

    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> i32 {
        if !(0.0..=1.0).contains(&value) {
            return kInvalidArgument;
        }
        self.values.borrow_mut().insert(id, value);
        kResultOk
    }

    unsafe fn endEdit(&self, _: ParamID) -> i32 {
        kResultOk
    }

    unsafe fn restartComponent(&self, flags: i32) -> i32 {
        if flags & kParamValuesChanged != 0 {
            self.read_params.set(true);
        }
        kResultOk
    }
}

pub(super) struct ParameterChanges(ComWrapper<ParameterList>);

impl ParameterChanges {
    fn new(values: &BTreeMap<ParamID, ParamValue>) -> Self {
        let queues = values
            .iter()
            .map(|(&id, &value)| {
                ComWrapper::new(ParameterQueue { id, value })
                    .to_com_ptr::<IParamValueQueue>()
                    .expect("parameter value queue")
            })
            .collect();
        Self(ComWrapper::new(ParameterList(queues)))
    }

    pub(super) fn as_ptr(&self) -> *mut IParameterChanges {
        self.0
            .as_com_ref::<IParameterChanges>()
            .expect("parameter list")
            .as_ptr()
    }
}

struct ParameterList(Vec<ComPtr<IParamValueQueue>>);

impl Class for ParameterList {
    type Interfaces = (IParameterChanges,);
}

impl IParameterChangesTrait for ParameterList {
    unsafe fn getParameterCount(&self) -> i32 {
        self.0.len() as i32
    }

    unsafe fn getParameterData(&self, index: i32) -> *mut IParamValueQueue {
        self.0
            .get(index as usize)
            .map_or(ptr::null_mut(), ComPtr::as_ptr)
    }

    unsafe fn addParameterData(&self, _: *const ParamID, _: *mut i32) -> *mut IParamValueQueue {
        ptr::null_mut()
    }
}

struct ParameterQueue {
    id: ParamID,
    value: ParamValue,
}

impl Class for ParameterQueue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for ParameterQueue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id
    }
    unsafe fn getPointCount(&self) -> i32 {
        1
    }

    unsafe fn getPoint(&self, index: i32, offset: *mut i32, value: *mut ParamValue) -> i32 {
        if index != 0 || offset.is_null() || value.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the plug-in provided writable output arguments.
        unsafe {
            offset.write(0);
            value.write(self.value);
        }
        kResultOk
    }

    unsafe fn addPoint(&self, _: i32, _: ParamValue, _: *mut i32) -> i32 {
        kNotImplemented
    }
}

#[derive(Default)]
struct StateStream(RefCell<Cursor<Vec<u8>>>);

impl Class for StateStream {
    type Interfaces = (IBStream,);
}

impl IBStreamTrait for StateStream {
    unsafe fn read(&self, buffer: *mut c_void, bytes: i32, result: *mut i32) -> i32 {
        if buffer.is_null() || bytes < 0 {
            return kInvalidArgument;
        }
        // SAFETY: the plug-in provides a buffer of at least bytes length.
        let output = unsafe { std::slice::from_raw_parts_mut(buffer.cast::<u8>(), bytes as usize) };
        let Ok(count) = self.0.borrow_mut().read(output) else {
            return kResultFalse;
        };
        if !result.is_null() {
            unsafe { result.write(count as i32) };
        }
        if count == bytes as usize {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn write(&self, buffer: *mut c_void, bytes: i32, result: *mut i32) -> i32 {
        if buffer.is_null() || bytes < 0 {
            return kInvalidArgument;
        }
        // SAFETY: the plug-in provides at least bytes readable bytes.
        let input = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), bytes as usize) };
        if self.0.borrow_mut().write_all(input).is_err() {
            return kResultFalse;
        }
        if !result.is_null() {
            unsafe { result.write(bytes) };
        }
        kResultOk
    }

    unsafe fn seek(&self, offset: i64, mode: i32, result: *mut i64) -> i32 {
        let from = if mode == kIBSeekSet as i32 && offset >= 0 {
            SeekFrom::Start(offset as u64)
        } else if mode == kIBSeekCur as i32 {
            SeekFrom::Current(offset)
        } else if mode == kIBSeekEnd as i32 {
            SeekFrom::End(offset)
        } else {
            return kInvalidArgument;
        };
        let Ok(position) = self.0.borrow_mut().seek(from) else {
            return kResultFalse;
        };
        if !result.is_null() {
            unsafe { result.write(position as i64) };
        }
        kResultOk
    }

    unsafe fn tell(&self, result: *mut i64) -> i32 {
        if result.is_null() {
            return kInvalidArgument;
        }
        unsafe { result.write(self.0.borrow().position() as i64) };
        kResultOk
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires TAL-Pha in a standard macOS VST3 folder"]
    fn tal_pha_editor_parameter_changes_reach_the_instrument() {
        use crate::playback::Timeline;
        use crate::score::Score;
        use std::num::NonZeroU32;

        let path = installed_bundles()
            .into_iter()
            .find(|path| path.ends_with("/TAL-Pha.vst3"))
            .expect("TAL-Pha is installed");
        let mut instrument = Processor::open(Path::new(&path)).unwrap();
        let controller = Controller::new(&instrument).unwrap();
        let timeline = Timeline::from_score(&Score::example(), &[])
            .unwrap()
            .at_sample_rate(NonZeroU32::new(48_000).unwrap())
            .unwrap();
        // SAFETY: the edit controller is initialized and supplies numeric
        // parameter IDs, and the output structure lives through each query.
        let volume = unsafe {
            (0..controller.ptr.getParameterCount()).find_map(|index| {
                let mut info: ParameterInfo = std::mem::zeroed();
                if controller.ptr.getParameterInfo(index, &mut info) != kResultOk {
                    return None;
                }
                let len = info
                    .title
                    .iter()
                    .position(|&unit| unit == 0)
                    .unwrap_or(info.title.len());
                let name = String::from_utf16_lossy(&info.title[..len]).to_ascii_lowercase();
                (name.contains("volume")
                    && !name.contains("velocity")
                    && info.flags & kIsReadOnly == 0)
                    .then_some(info.id)
            })
        }
        .expect("volume parameter");
        let render = |instrument: &mut Processor, value| {
            // SAFETY: this is a normalized edit to a known parameter.
            unsafe { controller.handler.performEdit(volume, value) };
            let parameters = controller.changes();
            let frames = instrument.render(&timeline, 0, Some(&parameters)).unwrap();
            frames
                .iter()
                .map(|value| f64::from(*value).powi(2))
                .sum::<f64>()
        };
        let low = render(&mut instrument, 0.0);
        let high = render(&mut instrument, 0.9);
        assert!(
            high > low * 2.0,
            "expected volume edit to raise signal energy: {low} to {high}"
        );
    }

    #[test]
    fn editor_changes_use_one_queue_per_parameter_at_the_start_of_rendering() {
        let handler = ComponentHandler::default();
        // SAFETY: these callbacks use only numeric arguments.
        unsafe {
            assert_eq!(handler.performEdit(15, 0.25), kResultOk);
            assert_eq!(handler.performEdit(15, 0.75), kResultOk);
            assert_eq!(handler.performEdit(18, 0.5), kResultOk);
            assert_eq!(handler.performEdit(19, f64::NAN), kInvalidArgument);
        }
        let changes = ParameterChanges::new(&handler.values.borrow());
        // SAFETY: changes owns the COM list and its queues through these calls.
        unsafe {
            let list = ComRef::from_raw(changes.as_ptr()).unwrap();
            assert_eq!(list.getParameterCount(), 2);
            let first = ComRef::from_raw(list.getParameterData(0)).unwrap();
            let mut offset = -1;
            let mut value = 0.0;
            assert_eq!(first.getParameterId(), 15);
            assert_eq!(first.getPoint(0, &mut offset, &mut value), kResultOk);
            assert_eq!((offset, value), (0, 0.75));
        }
    }
}
