//! VST3 wrapper: one class that is both the audio processor and the edit controller.
//!
//! Parameter edits apply at once in every path (host `setParamNormalized`, editor edits, and the
//! changes that arrive in `process`, at their sample offsets).

#![allow(non_snake_case)]

use std::ffi::{c_void, CStr};
use std::marker::PhantomData;
use std::ptr;
use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use mini_core::{Engine, Shared};
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper};

use crate::events::{self, Change};
use crate::{current_latency, current_tail, editor_frame, Plugin, VENDOR, VERSION};

mod latency;

fn tuid(bytes: [u8; 16]) -> TUID {
    bytes.map(|b| b as std::ffi::c_char)
}

fn copy_cstr(src: &str, dst: &mut [std::ffi::c_char]) {
    let n = src.len().min(dst.len().saturating_sub(1));
    for (d, s) in dst.iter_mut().zip(src.bytes().take(n)) {
        *d = s as std::ffi::c_char;
    }
    if let Some(end) = dst.get_mut(n) {
        *end = 0;
    }
}

fn copy_wstr(src: &str, dst: &mut [char16]) {
    let mut n = 0;
    let room = dst.len().saturating_sub(1);
    for (d, s) in dst.iter_mut().take(room).zip(src.encode_utf16()) {
        *d = s as char16;
        n += 1;
    }
    if let Some(end) = dst.get_mut(n) {
        *end = 0;
    }
}

unsafe fn read_wstr(ptr: *const char16) -> String {
    let mut len = 0;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr as *const u16, len))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn sdk_version() -> &'static str {
    unsafe { CStr::from_ptr(SDKVersionString).to_str().unwrap_or("VST 3.8.0") }
}

// ------------------------------------------------------------------ factory

pub struct Factory<P>(PhantomData<P>);

impl<P: Plugin> Class for Factory<P> {
    type Interfaces = (IPluginFactory3,);
}

impl<P: Plugin> IPluginFactoryTrait for Factory<P> {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        let info = &mut *info;
        copy_cstr(VENDOR, &mut info.vendor);
        copy_cstr("", &mut info.url);
        copy_cstr("", &mut info.email);
        info.flags = PFactoryInfo_::FactoryFlags_::kUnicode as int32;
        kResultOk
    }

    unsafe fn countClasses(&self) -> int32 {
        1
    }

    unsafe fn getClassInfo(&self, index: int32, info: *mut PClassInfo) -> tresult {
        if index != 0 {
            return kInvalidArgument;
        }
        let info = &mut *info;
        info.cid = tuid(P::INFO.vst3_id);
        info.cardinality = PClassInfo_::ClassCardinality_::kManyInstances as int32;
        copy_cstr("Audio Module Class", &mut info.category);
        copy_cstr(P::INFO.name_str(), &mut info.name);
        kResultOk
    }

    unsafe fn createInstance(&self, cid: FIDString, iid: FIDString, obj: *mut *mut c_void) -> tresult {
        if *(cid as *const TUID) != tuid(P::INFO.vst3_id) {
            return kInvalidArgument;
        }
        let component = ComWrapper::new(Component::<P>::new());
        let unknown = component.as_com_ref::<FUnknown>().expect("FUnknown");
        let ptr = unknown.as_ptr();
        ((*(*ptr).vtbl).queryInterface)(ptr, iid as *const TUID, obj)
    }
}

impl<P: Plugin> IPluginFactory2Trait for Factory<P> {
    unsafe fn getClassInfo2(&self, index: int32, info: *mut PClassInfo2) -> tresult {
        if index != 0 {
            return kInvalidArgument;
        }
        let info = &mut *info;
        info.cid = tuid(P::INFO.vst3_id);
        info.cardinality = PClassInfo_::ClassCardinality_::kManyInstances as int32;
        copy_cstr("Audio Module Class", &mut info.category);
        copy_cstr(P::INFO.name_str(), &mut info.name);
        info.classFlags = 0;
        copy_cstr(P::INFO.vst3_category, &mut info.subCategories);
        copy_cstr(VENDOR, &mut info.vendor);
        copy_cstr(VERSION, &mut info.version);
        copy_cstr(sdk_version(), &mut info.sdkVersion);
        kResultOk
    }
}

impl<P: Plugin> IPluginFactory3Trait for Factory<P> {
    unsafe fn getClassInfoUnicode(&self, index: int32, info: *mut PClassInfoW) -> tresult {
        if index != 0 {
            return kInvalidArgument;
        }
        let info = &mut *info;
        info.cid = tuid(P::INFO.vst3_id);
        info.cardinality = PClassInfo_::ClassCardinality_::kManyInstances as int32;
        copy_cstr("Audio Module Class", &mut info.category);
        copy_wstr(P::INFO.name_str(), &mut info.name);
        info.classFlags = 0;
        copy_cstr(P::INFO.vst3_category, &mut info.subCategories);
        copy_wstr(VENDOR, &mut info.vendor);
        copy_wstr(VERSION, &mut info.version);
        copy_wstr(sdk_version(), &mut info.sdkVersion);
        kResultOk
    }

    unsafe fn setHostContext(&self, _context: *mut FUnknown) -> tresult {
        kResultOk
    }
}

/// The factory object handed to the host by `GetPluginFactory`.
pub fn factory<P: Plugin>() -> *mut c_void {
    ComWrapper::new(Factory::<P>(PhantomData)).to_com_ptr::<IPluginFactory>().expect("IPluginFactory").into_raw().cast()
}

// ------------------------------------------------------------------ component

struct Main {
    sample_rate: f32,
    max_block: usize,
    channels: usize,
    handler: Option<ComPtr<IComponentHandler>>,
    /// Only a new activation can change the delay of a running engine.
    latency: Option<u32>,
    restart_asked: bool,
    pending: Arc<AtomicU64>,
    timer: Option<latency::Timer>,
}

unsafe impl Send for Main {}

/// A controller edit or a restored state supersedes any older process notification.
fn check_latency<P: Plugin>(shared: &Shared, main: &Mutex<Main>) {
    let m = lock(main);
    m.pending.swap(0, Ordering::AcqRel);
    let now = current_latency::<P>(shared, m.sample_rate);
    drop(m);
    request_latency(main, now);
}

/// Host UI thread only. The host can re-enter setActive during restartComponent.
fn request_latency(main: &Mutex<Main>, now: u32) {
    let mut m = lock(main);
    let Some(active) = m.latency else { return };
    if now == active || m.restart_asked {
        return;
    }
    let Some(handler) = m.handler.clone() else { return };
    m.restart_asked = true;
    drop(m);
    if unsafe { handler.restartComponent(RestartFlags_::kLatencyChanged as int32) } != kResultOk {
        lock(main).restart_asked = false;
    }
}

pub struct Component<P: Plugin> {
    shared: Arc<Shared>,
    main: Arc<Mutex<Main>>,
    /// Last completed block's requested delay plus one. Zero means no request.
    pending: Arc<AtomicU64>,
    /// Locked by the audio thread in `process`; the host never calls `setActive` while
    /// processing, so it is never contended there.
    engine: Mutex<Option<Engine<P::Dsp>>>,
}

impl<P: Plugin> Component<P> {
    fn new() -> Self {
        let pending = Arc::new(AtomicU64::new(0));
        Self {
            shared: Arc::new(Shared::new(P::PARAMS)),
            main: Arc::new(Mutex::new(Main {
                sample_rate: 48000.0,
                max_block: 1024,
                channels: 2,
                handler: None,
                latency: None,
                restart_asked: false,
                pending: pending.clone(),
                timer: None,
            })),
            pending,
            engine: Mutex::new(None),
        }
    }

    fn index(&self, id: ParamID) -> Option<usize> {
        (id < self.shared.defs.len() as u32).then_some(id as usize)
    }
}

impl<P: Plugin> Class for Component<P> {
    type Interfaces = (IComponent, IAudioProcessor, IProcessContextRequirements, IEditController);
}

impl<P: Plugin> IPluginBaseTrait for Component<P> {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        self.setComponentHandler(ptr::null_mut())
    }
}

impl<P: Plugin> IComponentTrait for Component<P> {
    unsafe fn getControllerClassId(&self, _class_id: *mut TUID) -> tresult {
        // Single component: the host gets the controller from this object.
        kNotImplemented
    }

    unsafe fn setIoMode(&self, _mode: IoMode) -> tresult {
        kResultOk
    }

    unsafe fn getBusCount(&self, media: MediaType, _dir: BusDirection) -> int32 {
        (media == MediaTypes_::kAudio as MediaType) as int32
    }

    unsafe fn getBusInfo(&self, media: MediaType, dir: BusDirection, index: int32, bus: *mut BusInfo) -> tresult {
        if media != MediaTypes_::kAudio as MediaType || index != 0 {
            return kInvalidArgument;
        }
        let bus = &mut *bus;
        bus.mediaType = media;
        bus.direction = dir;
        bus.channelCount = lock(&self.main).channels as int32;
        copy_wstr(if dir == BusDirections_::kInput as BusDirection { "Input" } else { "Output" }, &mut bus.name);
        bus.busType = BusTypes_::kMain as BusType;
        bus.flags = BusInfo_::BusFlags_::kDefaultActive as uint32;
        kResultOk
    }

    unsafe fn getRoutingInfo(&self, _in_info: *mut RoutingInfo, _out_info: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn activateBus(&self, _media: MediaType, _dir: BusDirection, _index: int32, _state: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setActive(&self, state: TBool) -> tresult {
        let mut main = lock(&self.main);
        self.pending.store(0, Ordering::Release);
        main.latency = (state != 0).then(|| current_latency::<P>(&self.shared, main.sample_rate));
        main.restart_asked = false;
        *lock(&self.engine) = main.latency.map(|delay| Engine::new(&self.shared, main.sample_rate, main.max_block, delay));
        kResultOk
    }

    unsafe fn setState(&self, state: *mut IBStream) -> tresult {
        let Some(stream) = ComRef::from_raw(state) else { return kResultFalse };
        let mut bytes = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let mut read: int32 = 0;
            if stream.read(buf.as_mut_ptr().cast(), buf.len() as int32, &mut read) != kResultOk || read <= 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..read as usize]);
        }
        self.shared.load_state(&String::from_utf8_lossy(&bytes));
        check_latency::<P>(&self.shared, &self.main);
        kResultOk
    }

    unsafe fn getState(&self, state: *mut IBStream) -> tresult {
        let Some(stream) = ComRef::from_raw(state) else { return kResultFalse };
        let text = self.shared.save_state();
        let mut written: int32 = 0;
        if stream.write(text.as_ptr() as *mut c_void, text.len() as int32, &mut written) == kResultOk {
            kResultOk
        } else {
            kResultFalse
        }
    }
}

impl<P: Plugin> IAudioProcessorTrait for Component<P> {
    unsafe fn setBusArrangements(&self, inputs: *mut SpeakerArrangement, num_ins: int32, outputs: *mut SpeakerArrangement, num_outs: int32) -> tresult {
        if num_ins != 1 || num_outs != 1 {
            return kResultFalse;
        }
        let channels = match (*inputs, *outputs) {
            (SpeakerArr::kStereo, SpeakerArr::kStereo) => 2,
            (SpeakerArr::kMono, SpeakerArr::kMono) => 1,
            _ => return kResultFalse,
        };
        lock(&self.main).channels = channels;
        kResultTrue
    }

    unsafe fn getBusArrangement(&self, _dir: BusDirection, index: int32, arrangement: *mut SpeakerArrangement) -> tresult {
        if index != 0 {
            return kInvalidArgument;
        }
        *arrangement = if lock(&self.main).channels == 1 { SpeakerArr::kMono } else { SpeakerArr::kStereo };
        kResultOk
    }

    unsafe fn canProcessSampleSize(&self, size: int32) -> tresult {
        if size == SymbolicSampleSizes_::kSample32 as int32 { kResultTrue } else { kResultFalse }
    }

    unsafe fn getLatencySamples(&self) -> uint32 {
        let main = lock(&self.main);
        main.latency.unwrap_or_else(|| current_latency::<P>(&self.shared, main.sample_rate))
    }

    unsafe fn setupProcessing(&self, setup: *mut ProcessSetup) -> tresult {
        let setup = &*setup;
        let mut main = lock(&self.main);
        main.sample_rate = setup.sampleRate as f32;
        main.max_block = setup.maxSamplesPerBlock.max(1) as usize;
        self.shared.set_sample_rate(setup.sampleRate as f32);
        kResultOk
    }

    unsafe fn setProcessing(&self, state: TBool) -> tresult {
        if state == 0 {
            if let Ok(mut engine) = self.engine.try_lock() {
                if let Some(engine) = engine.as_mut() {
                    engine.reset();
                }
            }
        }
        kResultOk
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        let data = &*data;
        // Publish only the final setting. Never lock Main, call the host, or post
        // window messages here, including during a parameter-only flush.
        let before = P::LATENCY_PARAM.map(|i| self.shared.params.get(i));
        let publish_latency = || {
            if before != P::LATENCY_PARAM.map(|i| self.shared.params.get(i)) {
                let delay = current_latency::<P>(&self.shared, self.shared.sample_rate());
                self.pending.store(u64::from(delay) + 1, Ordering::Release);
            }
        };
        // VST3 provides one queue per changed parameter, each in sample order.
        const { assert!(P::PARAMS.len() <= crate::MAX_PARAMS) }
        let list = ComRef::from_raw(data.inputParameterChanges);
        let queues = (0..list.map_or(0, |list| list.getParameterCount())).filter_map(|i| {
            let queue = ComRef::from_raw(list?.getParameterData(i))?;
            let index = self.index(queue.getParameterId())?;
            Some((0..queue.getPointCount()).filter_map(move |p| {
                let (mut offset, mut value) = (0, 0.0_f64);
                if queue.getPoint(p, &mut offset, &mut value) != kResultOk || !value.is_finite() {
                    return None;
                }
                Some(Change { offset: offset.max(0) as u32, index, normalized: value as f32 })
            }))
        });
        let frames = data.numSamples.max(0) as usize;
        if frames == 0 || data.numInputs < 1 || data.numOutputs < 1 || data.inputs.is_null() || data.outputs.is_null() {
            // Parameter flush without audio: apply the final values.
            queues.flatten().for_each(|change| change.apply(&self.shared));
            publish_latency();
            return kResultOk;
        }
        let Ok(mut engine) = self.engine.try_lock() else { return kResultOk };
        let Some(engine) = engine.as_mut() else { return kResultOk };
        let (input, output) = (&*data.inputs, &mut *data.outputs);
        let channels = (output.numChannels.min(input.numChannels).max(0) as usize).min(2);
        let (ins, outs) = (input.__field0.channelBuffers32, output.__field0.channelBuffers32);
        if ins.is_null() || outs.is_null() || channels == 0 {
            return kResultOk;
        }
        let mut slices: [&mut [f32]; 2] = [&mut [], &mut []];
        for (ch, slot) in slices.iter_mut().enumerate().take(channels) {
            let (src, dst) = (*ins.add(ch), *outs.add(ch));
            if src.is_null() || dst.is_null() {
                return kResultOk;
            }
            if src != dst {
                ptr::copy_nonoverlapping(src, dst, frames);
            }
            *slot = std::slice::from_raw_parts_mut(dst, frames);
        }
        output.silenceFlags = 0;
        let tempo = match data.processContext.as_ref() {
            Some(c) if c.state & ProcessContext_::StatesAndFlags_::kTempoValid as u32 != 0 => c.tempo as f32,
            _ => 120.0,
        };
        // Hosts can send each block-start edit in a separate queue. Drain these
        // in host order before keeping a cursor for each remaining curve.
        let curves = queues.filter_map(|queue| {
            let mut points = queue.peekable();
            while let Some(change) = points.next_if(|change| change.offset == 0) {
                change.apply(&self.shared);
            }
            points.peek()?;
            Some(points)
        });
        let [left, right] = slices;
        events::render(events::merge(curves), &self.shared, engine, left, (channels == 2).then_some(right), tempo);
        publish_latency();
        kResultOk
    }

    unsafe fn getTailSamples(&self) -> uint32 {
        current_tail::<P>(&self.shared)
    }
}

impl<P: Plugin> IProcessContextRequirementsTrait for Component<P> {
    unsafe fn getProcessContextRequirements(&self) -> uint32 {
        IProcessContextRequirements_::Flags_::kNeedTempo as uint32
    }
}

impl<P: Plugin> IEditControllerTrait for Component<P> {
    unsafe fn setComponentState(&self, _state: *mut IBStream) -> tresult {
        // Same object as the component: its state is already loaded.
        kResultOk
    }

    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getParameterCount(&self) -> int32 {
        self.shared.defs.len() as int32
    }

    unsafe fn getParameterInfo(&self, index: int32, info: *mut ParameterInfo) -> tresult {
        let Some(i) = u32::try_from(index).ok().and_then(|i| self.index(i)) else { return kInvalidArgument };
        let def = &self.shared.defs[i];
        let info = &mut *info;
        info.id = i as u32;
        copy_wstr(def.name, &mut info.title);
        copy_wstr(def.name, &mut info.shortTitle);
        copy_wstr("", &mut info.units);
        info.stepCount = def.steps() as int32;
        info.defaultNormalizedValue = f64::from(def.default_normalized());
        info.unitId = kRootUnitId;
        let mut flags = ParameterInfo_::ParameterFlags_::kCanAutomate as int32;
        if i == self.shared.bypass_index() {
            flags |= ParameterInfo_::ParameterFlags_::kIsBypass as int32;
        } else if def.steps() > 1 {
            flags |= ParameterInfo_::ParameterFlags_::kIsList as int32;
        }
        info.flags = flags;
        kResultOk
    }

    unsafe fn getParamStringByValue(&self, id: ParamID, value: ParamValue, string: *mut String128) -> tresult {
        let Some(i) = self.index(id) else { return kInvalidArgument };
        copy_wstr(&self.shared.defs[i].text(value as f32), &mut *string);
        kResultOk
    }

    unsafe fn getParamValueByString(&self, id: ParamID, string: *mut TChar, value: *mut ParamValue) -> tresult {
        let Some(i) = self.index(id) else { return kInvalidArgument };
        match self.shared.defs[i].parse(&read_wstr(string as *const char16)) {
            Some(v) => {
                *value = f64::from(v);
                kResultOk
            }
            None => kResultFalse,
        }
    }

    unsafe fn normalizedParamToPlain(&self, id: ParamID, value: ParamValue) -> ParamValue {
        self.index(id).map_or(value, |i| f64::from(self.shared.defs[i].to_plain(value as f32)))
    }

    unsafe fn plainParamToNormalized(&self, id: ParamID, plain: ParamValue) -> ParamValue {
        self.index(id).map_or(plain, |i| f64::from(self.shared.defs[i].to_normalized(plain as f32)))
    }

    unsafe fn getParamNormalized(&self, id: ParamID) -> ParamValue {
        self.index(id).map_or(0.0, |i| f64::from(self.shared.params.get(i)))
    }

    unsafe fn setParamNormalized(&self, id: ParamID, value: ParamValue) -> tresult {
        let Some(i) = self.index(id) else { return kInvalidArgument };
        self.shared.params.set(i, value as f32);
        check_latency::<P>(&self.shared, &self.main);
        kResultOk
    }

    unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
        let handler = ComRef::from_raw(handler).map(|h| h.to_com_ptr());
        let connected = handler.is_some();
        let timer = if connected && P::LATENCY_PARAM.is_some() {
            let Some(timer) = latency::Timer::new(&self.main, self.pending.clone()) else { return kInternalError };
            Some(timer)
        } else {
            None
        };
        let mut main = lock(&self.main);
        let old_timer = std::mem::replace(&mut main.timer, timer);
        let old_handler = std::mem::replace(&mut main.handler, handler);
        main.restart_asked = false;
        drop(main);
        drop(old_timer);
        drop(old_handler);
        if connected {
            check_latency::<P>(&self.shared, &self.main);
        }
        kResultOk
    }

    unsafe fn createView(&self, name: FIDString) -> *mut IPlugView {
        if name.is_null() || CStr::from_ptr(name) != CStr::from_ptr(ViewType::kEditor) {
            return ptr::null_mut();
        }
        let view = ComWrapper::new(View::<P> { shared: self.shared.clone(), main: self.main.clone(), state: Mutex::new(ViewState::default()), this: AtomicPtr::default(), _p: PhantomData });
        let ptr = view.to_com_ptr::<IPlugView>().expect("IPlugView").into_raw();
        // Kept without a reference count, only to name ourselves in IPlugFrame::resizeView.
        view.this.store(ptr, Ordering::Relaxed);
        ptr
    }
}

// ------------------------------------------------------------------ view

#[derive(Default)]
struct ViewState {
    window: Option<mini_ui::Window>,
    frame: Option<ComPtr<IPlugFrame>>,
    scale: f32,
    /// The host's window the editor lives in (an HWND), kept to reopen at a new scale.
    parent: usize,
}

unsafe impl Send for ViewState {}
unsafe impl<P> Send for View<P> {}
unsafe impl<P> Sync for View<P> {}

pub struct View<P> {
    shared: Arc<Shared>,
    main: Arc<Mutex<Main>>,
    state: Mutex<ViewState>,
    this: AtomicPtr<IPlugView>,
    _p: PhantomData<P>,
}

/// The editor's link to the host (UI thread only): the component handler for edits and the
/// plug frame for resizes.
struct Handler {
    handler: Option<ComPtr<IComponentHandler>>,
    /// Runs after each finished edit: a restart request when the latency should change.
    check: Box<dyn Fn()>,
    frame: Option<ComPtr<IPlugFrame>>,
    view: *mut IPlugView,
    scale: f32,
}

impl mini_ui::HostEdits for Handler {
    fn begin(&self, index: usize) {
        if let Some(h) = &self.handler {
            unsafe { h.beginEdit(index as u32) };
        }
    }

    fn perform(&self, index: usize, normalized: f32) {
        if let Some(h) = &self.handler {
            unsafe { h.performEdit(index as u32, f64::from(normalized)) };
        }
    }

    fn end(&self, index: usize) {
        if let Some(h) = &self.handler {
            unsafe { h.endEdit(index as u32) };
        }
        (self.check)();
    }

    fn resize(&self, width: u32, height: u32) -> bool {
        let Some(frame) = &self.frame else { return false };
        let (w, h) = mini_ui::physical((width, height), self.scale);
        let mut rect = ViewRect { left: 0, top: 0, right: w as int32, bottom: h as int32 };
        unsafe { frame.resizeView(self.view, &mut rect) == kResultOk }
    }
}

impl<P: Plugin> View<P> {
    fn scale(&self) -> f32 {
        let s = lock(&self.state).scale;
        if s > 0.0 { s } else { 1.0 }
    }

    fn open(&self, parent: *mut c_void) -> Option<mini_ui::Window> {
        // One lock at a time: the guards below must not overlap (std mutexes do not re-enter).
        let scale = self.scale();
        let frame = lock(&self.state).frame.clone();
        let handler = lock(&self.main).handler.clone();
        let (shared, main) = (self.shared.clone(), self.main.clone());
        let check: Box<dyn Fn()> = Box::new(move || check_latency::<P>(&shared, &main));
        let handler = Handler { handler, check, frame, view: self.this.load(Ordering::Relaxed), scale };
        let frame = editor_frame::<P>(self.shared.clone(), Box::new(handler));
        mini_ui::open(parent, P::INFO.name_str(), self.scale(), self.shared.clone(), frame)
    }

    fn physical_size(&self) -> (i32, i32) {
        let (w, h) = mini_ui::physical(mini_ui::constrain(self.shared.editor_size(mini_ui::DEFAULT_SIZE)), self.scale());
        (w as i32, h as i32)
    }
}

impl<P: Plugin> Class for View<P> {
    type Interfaces = (IPlugView, IPlugViewContentScaleSupport);
}

impl<P: Plugin> IPlugViewTrait for View<P> {
    unsafe fn isPlatformTypeSupported(&self, kind: FIDString) -> tresult {
        if !kind.is_null() && CStr::from_ptr(kind) == CStr::from_ptr(kPlatformTypeHWND) { kResultTrue } else { kResultFalse }
    }

    unsafe fn attached(&self, parent: *mut c_void, kind: FIDString) -> tresult {
        if self.isPlatformTypeSupported(kind) != kResultTrue || parent.is_null() {
            return kResultFalse;
        }
        lock(&self.state).parent = parent as usize;
        let Some(window) = self.open(parent) else { return kResultFalse };
        lock(&self.state).window = Some(window);
        kResultOk
    }

    unsafe fn removed(&self) -> tresult {
        let window = lock(&self.state).window.take();
        drop(window);
        kResultOk
    }

    unsafe fn onWheel(&self, _distance: f32) -> tresult {
        kResultFalse
    }

    unsafe fn onKeyDown(&self, _key: char16, _code: int16, _modifiers: int16) -> tresult {
        kResultFalse
    }

    unsafe fn onKeyUp(&self, _key: char16, _code: int16, _modifiers: int16) -> tresult {
        kResultFalse
    }

    unsafe fn getSize(&self, size: *mut ViewRect) -> tresult {
        if size.is_null() {
            return kResultFalse;
        }
        let (w, h) = self.physical_size();
        *size = ViewRect { left: 0, top: 0, right: w, bottom: h };
        kResultOk
    }

    unsafe fn onSize(&self, new_size: *mut ViewRect) -> tresult {
        if new_size.is_null() {
            return kResultFalse;
        }
        let r = &*new_size;
        let physical = ((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32);
        let scale = self.scale();
        match &lock(&self.state).window {
            Some(window) => window.set_size(physical),
            None => self.shared.set_editor_size(mini_ui::constrain(((physical.0 as f32 / scale) as u32, (physical.1 as f32 / scale) as u32))),
        }
        kResultOk
    }

    unsafe fn onFocus(&self, _state: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setFrame(&self, frame: *mut IPlugFrame) -> tresult {
        lock(&self.state).frame = ComRef::from_raw(frame).map(|f| f.to_com_ptr());
        kResultOk
    }

    unsafe fn canResize(&self) -> tresult {
        kResultTrue
    }

    unsafe fn checkSizeConstraint(&self, rect: *mut ViewRect) -> tresult {
        if rect.is_null() {
            return kResultFalse;
        }
        let r = &mut *rect;
        let scale = self.scale();
        let logical = mini_ui::constrain((((r.right - r.left).max(1) as f32 / scale) as u32, ((r.bottom - r.top).max(1) as f32 / scale) as u32));
        let (w, h) = mini_ui::physical(logical, scale);
        r.right = r.left + w as int32;
        r.bottom = r.top + h as int32;
        kResultTrue
    }
}

impl<P: Plugin> IPlugViewContentScaleSupportTrait for View<P> {
    unsafe fn setContentScaleFactor(&self, factor: IPlugViewContentScaleSupport_::ScaleFactor) -> tresult {
        let factor = if factor > 0.0 { factor } else { 1.0 };
        let old = {
            let mut state = lock(&self.state);
            if (state.scale - factor).abs() < 1e-3 {
                return kResultOk;
            }
            state.scale = factor;
            state.window.take()
        };
        // The editor's scale is fixed when it opens, so reopen it at the new scale and ask the
        // host for the matching size.
        if let Some(old) = old {
            drop(old);
            let parent = lock(&self.state).parent as *mut c_void;
            let Some(window) = self.open(parent) else { return kResultFalse };
            lock(&self.state).window = Some(window);
            let frame = lock(&self.state).frame.clone();
            if let Some(frame) = frame {
                let (w, h) = self.physical_size();
                let mut rect = ViewRect { left: 0, top: 0, right: w, bottom: h };
                frame.resizeView(self.this.load(Ordering::Relaxed), &mut rect);
            }
        }
        kResultOk
    }
}
