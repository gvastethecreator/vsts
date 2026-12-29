//! CLAP wrapper. Extensions: audio ports (stereo or mono), params, state, latency, tail, gui (win32).
//!
//! Float and toggle parameters travel as normalized values (0..1); choice parameters as their
//! option index, so hosts show them as steps. Editor edits apply to the shared parameters at
//! once and reach the host as gesture and value events on the next `process` or `flush`.

use std::ffi::{c_char, c_void, CStr};
use std::marker::PhantomData;
use std::mem::size_of;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

pub use clap_sys as sys;
use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::*;
use clap_sys::ext::audio_ports::*;
use clap_sys::ext::audio_ports_config::*;
use clap_sys::ext::gui::*;
use clap_sys::ext::params::*;
use clap_sys::ext::state::*;
use clap_sys::ext::latency::*;
use clap_sys::ext::tail::*;
use clap_sys::factory::plugin_factory::*;
use clap_sys::host::clap_host;
use clap_sys::id::clap_id;
use clap_sys::plugin::*;
use clap_sys::process::*;
use clap_sys::stream::{clap_istream, clap_ostream};
use clap_sys::version::CLAP_VERSION;
use mini_core::{Engine, Kind, ParamDef, Shared};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::events::{self, Change};
use crate::{current_latency, current_tail, editor_frame, Plugin, VENDOR};

fn to_clap(def: &ParamDef, normalized: f32) -> f64 {
    match def.kind {
        Kind::Choice(_) => f64::from(def.to_plain(normalized)),
        _ => f64::from(normalized),
    }
}

fn from_clap(def: &ParamDef, value: f64) -> f32 {
    match def.kind {
        Kind::Choice(_) => def.to_normalized(value as f32),
        _ => value.clamp(0.0, 1.0) as f32,
    }
}

fn copy_cstr(src: &str, dst: &mut [c_char]) {
    let n = src.len().min(dst.len().saturating_sub(1));
    for (d, s) in dst.iter_mut().zip(src.bytes().take(n)) {
        *d = s as c_char;
    }
    if let Some(end) = dst.get_mut(n) {
        *end = 0;
    }
}

// ------------------------------------------------------------------ entry and factory

/// The plugin factory and its descriptor, built once per library.
#[repr(C)]
pub struct Factory {
    /// First field: the host's factory pointer is also a pointer to this struct.
    factory: clap_plugin_factory,
    descriptor: clap_plugin_descriptor,
    _features: Vec<*const c_char>,
    _strings: Vec<std::ffi::CString>,
}

unsafe impl Send for Factory {}
unsafe impl Sync for Factory {}

pub const fn entry(get_factory: unsafe extern "C" fn(*const c_char) -> *const c_void) -> clap_plugin_entry {
    clap_plugin_entry { clap_version: CLAP_VERSION, init: Some(entry_init), deinit: Some(entry_deinit), get_factory: Some(get_factory) }
}

unsafe extern "C" fn entry_init(_path: *const c_char) -> bool {
    true
}

unsafe extern "C" fn entry_deinit() {}

/// # Safety
/// `id` must be null or a valid C string.
pub unsafe fn get_factory<P: Plugin>(cell: &'static OnceLock<Factory>, id: *const c_char) -> *const c_void {
    if id.is_null() || CStr::from_ptr(id) != CLAP_PLUGIN_FACTORY_ID {
        return ptr::null();
    }
    let factory = cell.get_or_init(|| {
        let strings: Vec<std::ffi::CString> = [VENDOR, crate::VERSION].iter().map(|s| std::ffi::CString::new(*s).unwrap()).collect();
        let mut features: Vec<*const c_char> = P::INFO.clap_features.iter().map(|f| f.as_ptr()).collect();
        features.push(ptr::null());
        Factory {
            factory: clap_plugin_factory { get_plugin_count: Some(factory_count), get_plugin_descriptor: Some(factory_descriptor), create_plugin: Some(factory_create::<P>) },
            descriptor: clap_plugin_descriptor {
                clap_version: CLAP_VERSION,
                id: P::INFO.clap_id.as_ptr(),
                name: P::INFO.name.as_ptr(),
                vendor: strings[0].as_ptr(),
                url: c"".as_ptr(),
                manual_url: c"".as_ptr(),
                support_url: c"".as_ptr(),
                version: strings[1].as_ptr(),
                description: P::INFO.description.as_ptr(),
                features: features.as_ptr(),
            },
            _features: features,
            _strings: strings,
        }
    });
    factory as *const Factory as *const c_void
}

unsafe extern "C" fn factory_count(_f: *const clap_plugin_factory) -> u32 {
    1
}

unsafe extern "C" fn factory_descriptor(f: *const clap_plugin_factory, index: u32) -> *const clap_plugin_descriptor {
    if index == 0 { &(*(f as *const Factory)).descriptor } else { ptr::null() }
}

unsafe extern "C" fn factory_create<P: Plugin>(f: *const clap_plugin_factory, host: *const clap_host, id: *const c_char) -> *const clap_plugin {
    if host.is_null() || id.is_null() || CStr::from_ptr(id) != P::INFO.clap_id {
        return ptr::null();
    }
    let instance = Box::into_raw(Box::new(Instance::<P>::new(host, &(*(f as *const Factory)).descriptor)));
    (*instance).plugin.plugin_data = instance.cast();
    &(*instance).plugin
}

// ------------------------------------------------------------------ instance

#[derive(Clone, Copy)]
enum Edit {
    Begin(u32),
    Value(u32, f64),
    End(u32),
}

/// Editor edits on their way to the host: written on the UI thread, read in process or flush.
struct Edits {
    tx: Mutex<Producer<Edit>>,
    rx: Mutex<Consumer<Edit>>,
}

struct Main {
    sample_rate: f32,
    channels: usize,
    window: Option<mini_ui::Window>,
    parent: usize,
    scale: f32,
}

#[repr(C)]
struct Instance<P: Plugin> {
    /// First field: the host's `*const clap_plugin` is also a pointer to the instance.
    plugin: clap_plugin,
    host: *const clap_host,
    host_params: *const clap_host_params,
    host_tail: *const clap_host_tail,
    host_gui: *const clap_host_gui,
    shared: Arc<Shared>,
    edits: Arc<Edits>,
    main: Mutex<Main>,
    /// Locked by the audio thread; activation never overlaps processing.
    engine: Mutex<Option<Engine<P::Dsp>>>,
    tail: AtomicU32,
    /// The latency the engine was activated with, and whether a restart is already asked.
    latency: AtomicU32,
    restart_asked: AtomicBool,
    audio_ports: clap_plugin_audio_ports,
    ports_config: clap_plugin_audio_ports_config,
    params: clap_plugin_params,
    state: clap_plugin_state,
    tail_ext: clap_plugin_tail,
    latency_ext: clap_plugin_latency,
    gui: clap_plugin_gui,
}

impl<P: Plugin> Instance<P> {
    fn new(host: *const clap_host, desc: *const clap_plugin_descriptor) -> Self {
        let (tx, rx) = RingBuffer::new(1024);
        Self {
            plugin: clap_plugin {
                desc,
                plugin_data: ptr::null_mut(),
                init: Some(init::<P>),
                destroy: Some(destroy::<P>),
                activate: Some(activate::<P>),
                deactivate: Some(deactivate::<P>),
                start_processing: Some(start_processing),
                stop_processing: Some(stop_processing),
                reset: Some(reset::<P>),
                process: Some(process::<P>),
                get_extension: Some(get_extension::<P>),
                on_main_thread: Some(on_main_thread),
            },
            host,
            host_params: ptr::null(),
            host_tail: ptr::null(),
            host_gui: ptr::null(),
            shared: Arc::new(Shared::new(P::PARAMS)),
            edits: Arc::new(Edits { tx: Mutex::new(tx), rx: Mutex::new(rx) }),
            main: Mutex::new(Main { sample_rate: 48000.0, channels: 2, window: None, parent: 0, scale: 1.0 }),
            engine: Mutex::new(None),
            tail: AtomicU32::new(0),
            latency: AtomicU32::new(0),
            restart_asked: AtomicBool::new(false),
            audio_ports: clap_plugin_audio_ports { count: Some(ports_count), get: Some(ports_get::<P>) },
            ports_config: clap_plugin_audio_ports_config { count: Some(configs_count), get: Some(configs_get), select: Some(configs_select::<P>) },
            params: clap_plugin_params {
                count: Some(params_count::<P>),
                get_info: Some(params_info::<P>),
                get_value: Some(params_value::<P>),
                value_to_text: Some(params_to_text::<P>),
                text_to_value: Some(params_from_text::<P>),
                flush: Some(params_flush::<P>),
            },
            state: clap_plugin_state { save: Some(state_save::<P>), load: Some(state_load::<P>) },
            tail_ext: clap_plugin_tail { get: Some(tail_get::<P>) },
            latency_ext: clap_plugin_latency { get: Some(latency_get::<P>) },
            gui: clap_plugin_gui {
                is_api_supported: Some(gui_is_api_supported),
                get_preferred_api: Some(gui_preferred_api),
                create: Some(gui_create),
                destroy: Some(gui_destroy::<P>),
                set_scale: Some(gui_set_scale::<P>),
                get_size: Some(gui_get_size::<P>),
                can_resize: Some(gui_can_resize),
                get_resize_hints: Some(gui_resize_hints),
                adjust_size: Some(gui_adjust_size::<P>),
                set_size: Some(gui_set_size::<P>),
                set_parent: Some(gui_set_parent::<P>),
                set_transient: Some(gui_set_transient),
                suggest_title: Some(gui_suggest_title),
                show: Some(gui_show),
                hide: Some(gui_hide),
            },
        }
    }

    unsafe fn from<'a>(plugin: *const clap_plugin) -> &'a Self {
        &*(plugin as *const Self)
    }

    fn main(&self) -> MutexGuard<'_, Main> {
        self.main.lock().unwrap_or_else(|e| e.into_inner())
    }

    unsafe fn host_extension<T>(&self, id: &CStr) -> *const T {
        match (*self.host).get_extension {
            Some(get) => get(self.host, id.as_ptr()) as *const T,
            None => ptr::null(),
        }
    }

    fn index(&self, id: clap_id) -> Option<usize> {
        (id < self.shared.defs.len() as u32).then_some(id as usize)
    }

    /// Supported global parameter values from the host's sample-sorted event list.
    unsafe fn changes<'a>(&'a self, input: Option<&'a clap_input_events>) -> impl Iterator<Item = Change> + 'a {
        let count = input.and_then(|list| list.size.map(|size| size(list))).unwrap_or(0);
        (0..count).filter_map(move |i| {
            let list = input?;
            let header = (list.get?)(list, i).as_ref()?;
            if header.space_id != CLAP_CORE_EVENT_SPACE_ID || header.type_ != CLAP_EVENT_PARAM_VALUE || header.size < size_of::<clap_event_param_value>() as u32 {
                return None;
            }
            let event = &*(header as *const clap_event_header as *const clap_event_param_value);
            if event.note_id != -1 || event.port_index != -1 || event.channel != -1 || event.key != -1 || !event.value.is_finite() {
                return None;
            }
            let index = self.index(event.param_id)?;
            let normalized = from_clap(&self.shared.defs[index], event.value);
            Some(Change { offset: header.time, index, normalized })
        })
    }

    unsafe fn send_edits(&self, output: *const clap_output_events) {
        if output.is_null() {
            return;
        }
        let Some(push) = (*output).try_push else { return };
        let Ok(mut rx) = self.edits.rx.try_lock() else { return };
        while let Ok(edit) = rx.pop() {
            let header = |kind: u16, size: usize| clap_event_header { size: size as u32, time: 0, space_id: CLAP_CORE_EVENT_SPACE_ID, type_: kind, flags: CLAP_EVENT_IS_LIVE };
            match edit {
                Edit::Begin(id) | Edit::End(id) => {
                    let kind = if matches!(edit, Edit::Begin(_)) { CLAP_EVENT_PARAM_GESTURE_BEGIN } else { CLAP_EVENT_PARAM_GESTURE_END };
                    let event = clap_event_param_gesture { header: header(kind, size_of::<clap_event_param_gesture>()), param_id: id };
                    push(output, &event.header);
                }
                Edit::Value(id, value) => {
                    let event = clap_event_param_value {
                        header: header(CLAP_EVENT_PARAM_VALUE, size_of::<clap_event_param_value>()),
                        param_id: id,
                        cookie: ptr::null_mut(),
                        note_id: -1,
                        port_index: -1,
                        channel: -1,
                        key: -1,
                        value,
                    };
                    push(output, &event.header);
                }
            }
        }
    }

    /// Asks for a restart when the parameters want another latency (request_restart is
    /// thread-safe); the host reactivates and reads the new latency.
    unsafe fn check_latency(&self) {
        let now = current_latency::<P>(&self.shared, self.shared.sample_rate());
        if now != self.latency.load(Ordering::Relaxed) && !self.restart_asked.swap(true, Ordering::Relaxed) {
            if let Some(restart) = self.host.as_ref().and_then(|h| h.request_restart) {
                restart(self.host);
            }
        }
    }

    /// Tells the host when the tail length changed (CLAP allows this from the audio thread).
    unsafe fn check_tail(&self) {
        let tail = current_tail::<P>(&self.shared);
        if self.tail.swap(tail, Ordering::Relaxed) != tail {
            if let Some(changed) = self.host_tail.as_ref().and_then(|t| t.changed) {
                changed(self.host);
            }
        }
    }
}

unsafe extern "C" fn init<P: Plugin>(plugin: *const clap_plugin) -> bool {
    let this = &mut *(plugin as *mut Instance<P>);
    this.host_params = this.host_extension(CLAP_EXT_PARAMS);
    this.host_tail = this.host_extension(CLAP_EXT_TAIL);
    this.host_gui = this.host_extension(CLAP_EXT_GUI);
    true
}

unsafe extern "C" fn destroy<P: Plugin>(plugin: *const clap_plugin) {
    drop(Box::from_raw(plugin as *mut Instance<P>));
}

unsafe extern "C" fn activate<P: Plugin>(plugin: *const clap_plugin, sample_rate: f64, _min: u32, max: u32) -> bool {
    let this = Instance::<P>::from(plugin);
    let mut main = this.main();
    main.sample_rate = sample_rate as f32;
    this.shared.set_sample_rate(sample_rate as f32);
    let latency = current_latency::<P>(&this.shared, main.sample_rate);
    this.latency.store(latency, Ordering::Relaxed);
    this.restart_asked.store(false, Ordering::Relaxed);
    *this.engine.lock().unwrap_or_else(|e| e.into_inner()) = Some(Engine::new(&this.shared, main.sample_rate, max.max(1) as usize, latency));
    this.tail.store(current_tail::<P>(&this.shared), Ordering::Relaxed);
    true
}

unsafe extern "C" fn deactivate<P: Plugin>(plugin: *const clap_plugin) {
    *Instance::<P>::from(plugin).engine.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

unsafe extern "C" fn start_processing(_plugin: *const clap_plugin) -> bool {
    true
}

unsafe extern "C" fn stop_processing(_plugin: *const clap_plugin) {}

unsafe extern "C" fn reset<P: Plugin>(plugin: *const clap_plugin) {
    if let Ok(mut engine) = Instance::<P>::from(plugin).engine.try_lock() {
        if let Some(engine) = engine.as_mut() {
            engine.reset();
        }
    }
}

unsafe extern "C" fn process<P: Plugin>(plugin: *const clap_plugin, process: *const clap_process) -> clap_process_status {
    let this = Instance::<P>::from(plugin);
    let process = &*process;
    this.send_edits(process.out_events);
    let changes = this.changes(process.in_events.as_ref());
    let frames = process.frames_count as usize;
    if frames == 0 || process.audio_inputs_count < 1 || process.audio_outputs_count < 1 {
        changes.for_each(|change| change.apply(&this.shared));
        return CLAP_PROCESS_CONTINUE;
    }
    let Ok(mut engine) = this.engine.try_lock() else { return CLAP_PROCESS_CONTINUE };
    let Some(engine) = engine.as_mut() else { return CLAP_PROCESS_ERROR };
    let (Some(input), Some(output)) = (process.audio_inputs.as_ref(), process.audio_outputs.as_mut()) else { return CLAP_PROCESS_ERROR };
    let channels = (input.channel_count.min(output.channel_count) as usize).min(2);
    if input.data32.is_null() || output.data32.is_null() || channels == 0 {
        return CLAP_PROCESS_ERROR;
    }
    let mut slices: [&mut [f32]; 2] = [&mut [], &mut []];
    for (ch, slot) in slices.iter_mut().enumerate().take(channels) {
        let (src, dst) = (*input.data32.add(ch), *output.data32.add(ch));
        if src.is_null() || dst.is_null() {
            return CLAP_PROCESS_ERROR;
        }
        if src != dst {
            ptr::copy_nonoverlapping(src, dst, frames);
        }
        *slot = std::slice::from_raw_parts_mut(dst, frames);
    }
    output.constant_mask = 0;
    let tempo = match process.transport.as_ref() {
        Some(t) if t.flags & CLAP_TRANSPORT_HAS_TEMPO != 0 => t.tempo as f32,
        _ => 120.0,
    };
    let [left, right] = slices;
    events::render(changes, &this.shared, engine, left, (channels == 2).then_some(right), tempo);
    this.check_tail();
    this.check_latency();
    CLAP_PROCESS_CONTINUE
}

unsafe extern "C" fn get_extension<P: Plugin>(plugin: *const clap_plugin, id: *const c_char) -> *const c_void {
    if id.is_null() {
        return ptr::null();
    }
    let this = Instance::<P>::from(plugin);
    let id = CStr::from_ptr(id);
    if id == CLAP_EXT_AUDIO_PORTS {
        &this.audio_ports as *const _ as *const c_void
    } else if id == CLAP_EXT_AUDIO_PORTS_CONFIG {
        &this.ports_config as *const _ as *const c_void
    } else if id == CLAP_EXT_PARAMS {
        &this.params as *const _ as *const c_void
    } else if id == CLAP_EXT_STATE {
        &this.state as *const _ as *const c_void
    } else if id == CLAP_EXT_TAIL {
        &this.tail_ext as *const _ as *const c_void
    } else if id == CLAP_EXT_LATENCY {
        &this.latency_ext as *const _ as *const c_void
    } else if id == CLAP_EXT_GUI {
        &this.gui as *const _ as *const c_void
    } else {
        ptr::null()
    }
}

unsafe extern "C" fn on_main_thread(_plugin: *const clap_plugin) {}

// ------------------------------------------------------------------ audio ports

fn port_type(channels: usize) -> &'static CStr {
    if channels == 1 { CLAP_PORT_MONO } else { CLAP_PORT_STEREO }
}

unsafe extern "C" fn ports_count(_plugin: *const clap_plugin, _is_input: bool) -> u32 {
    1
}

unsafe extern "C" fn ports_get<P: Plugin>(plugin: *const clap_plugin, index: u32, is_input: bool, info: *mut clap_audio_port_info) -> bool {
    if index != 0 || info.is_null() {
        return false;
    }
    let channels = Instance::<P>::from(plugin).main().channels;
    let info = &mut *info;
    info.id = 0;
    copy_cstr(if is_input { "Input" } else { "Output" }, &mut info.name);
    info.flags = CLAP_AUDIO_PORT_IS_MAIN;
    info.channel_count = channels as u32;
    info.port_type = port_type(channels).as_ptr();
    info.in_place_pair = 0;
    true
}

/// Config 0 is stereo, config 1 is mono.
fn config_channels(id: clap_id) -> Option<usize> {
    match id {
        0 => Some(2),
        1 => Some(1),
        _ => None,
    }
}

unsafe extern "C" fn configs_count(_plugin: *const clap_plugin) -> u32 {
    2
}

unsafe extern "C" fn configs_get(_plugin: *const clap_plugin, index: u32, config: *mut clap_audio_ports_config) -> bool {
    let (Some(channels), false) = (config_channels(index), config.is_null()) else { return false };
    let config = &mut *config;
    config.id = index;
    copy_cstr(if channels == 1 { "Mono" } else { "Stereo" }, &mut config.name);
    config.input_port_count = 1;
    config.output_port_count = 1;
    config.has_main_input = true;
    config.main_input_channel_count = channels as u32;
    config.main_input_port_type = port_type(channels).as_ptr();
    config.has_main_output = true;
    config.main_output_channel_count = channels as u32;
    config.main_output_port_type = port_type(channels).as_ptr();
    true
}

unsafe extern "C" fn configs_select<P: Plugin>(plugin: *const clap_plugin, id: clap_id) -> bool {
    let Some(channels) = config_channels(id) else { return false };
    Instance::<P>::from(plugin).main().channels = channels;
    true
}

// ------------------------------------------------------------------ params

unsafe extern "C" fn params_count<P: Plugin>(_plugin: *const clap_plugin) -> u32 {
    P::PARAMS.len() as u32
}

unsafe extern "C" fn params_info<P: Plugin>(plugin: *const clap_plugin, index: u32, info: *mut clap_param_info) -> bool {
    let this = Instance::<P>::from(plugin);
    let (Some(i), false) = (this.index(index), info.is_null()) else { return false };
    let def = &P::PARAMS[i];
    let info = &mut *info;
    info.id = i as u32;
    info.flags = CLAP_PARAM_IS_AUTOMATABLE
        | if def.steps() > 0 { CLAP_PARAM_IS_STEPPED } else { 0 }
        | if i == this.shared.bypass_index() { CLAP_PARAM_IS_BYPASS } else { 0 };
    info.cookie = ptr::null_mut();
    copy_cstr(def.name, &mut info.name);
    copy_cstr("", &mut info.module);
    let (min, max) = match def.kind {
        Kind::Choice(_) => def.range(),
        _ => (0.0, 1.0),
    };
    info.min_value = f64::from(min);
    info.max_value = f64::from(max);
    info.default_value = to_clap(def, def.default_normalized());
    true
}

unsafe extern "C" fn params_value<P: Plugin>(plugin: *const clap_plugin, id: clap_id, value: *mut f64) -> bool {
    let this = Instance::<P>::from(plugin);
    let (Some(i), false) = (this.index(id), value.is_null()) else { return false };
    *value = to_clap(&P::PARAMS[i], this.shared.params.get(i));
    true
}

unsafe extern "C" fn params_to_text<P: Plugin>(plugin: *const clap_plugin, id: clap_id, value: f64, out: *mut c_char, size: u32) -> bool {
    let this = Instance::<P>::from(plugin);
    let (Some(i), false) = (this.index(id), out.is_null()) else { return false };
    let def = &P::PARAMS[i];
    copy_cstr(&def.text(from_clap(def, value)), std::slice::from_raw_parts_mut(out, size as usize));
    true
}

unsafe extern "C" fn params_from_text<P: Plugin>(plugin: *const clap_plugin, id: clap_id, text: *const c_char, value: *mut f64) -> bool {
    let this = Instance::<P>::from(plugin);
    let (Some(i), false, false) = (this.index(id), text.is_null(), value.is_null()) else { return false };
    let def = &P::PARAMS[i];
    match CStr::from_ptr(text).to_str().ok().and_then(|t| def.parse(t)) {
        Some(v) => {
            *value = to_clap(def, v);
            true
        }
        None => false,
    }
}

unsafe extern "C" fn params_flush<P: Plugin>(plugin: *const clap_plugin, input: *const clap_input_events, output: *const clap_output_events) {
    let this = Instance::<P>::from(plugin);
    // No audio timeline here: apply the values at once.
    this.changes(input.as_ref()).for_each(|change| change.apply(&this.shared));
    this.send_edits(output);
}

// ------------------------------------------------------------------ state

unsafe extern "C" fn state_save<P: Plugin>(plugin: *const clap_plugin, stream: *const clap_ostream) -> bool {
    let Some(write) = (*stream).write else { return false };
    let text = Instance::<P>::from(plugin).shared.save_state();
    let mut bytes = text.as_bytes();
    while !bytes.is_empty() {
        let n = write(stream, bytes.as_ptr().cast(), bytes.len() as u64);
        if n <= 0 {
            return false;
        }
        bytes = &bytes[n as usize..];
    }
    true
}

unsafe extern "C" fn state_load<P: Plugin>(plugin: *const clap_plugin, stream: *const clap_istream) -> bool {
    let Some(read) = (*stream).read else { return false };
    let mut bytes = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = read(stream, buf.as_mut_ptr().cast(), buf.len() as u64);
        if n < 0 {
            return false;
        }
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n as usize]);
    }
    let Ok(state) = std::str::from_utf8(&bytes) else { return false };
    if state.lines().next() != Some("mini 1") {
        return false;
    }
    let this = Instance::<P>::from(plugin);
    this.shared.load_state(state);
    // State loading runs on the main thread. Hosts cache parameter values between scans.
    if let Some(rescan) = this.host_params.as_ref().and_then(|params| params.rescan) {
        rescan(this.host, CLAP_PARAM_RESCAN_VALUES);
    }
    true
}

// ------------------------------------------------------------------ latency

unsafe extern "C" fn latency_get<P: Plugin>(plugin: *const clap_plugin) -> u32 {
    Instance::<P>::from(plugin).latency.load(Ordering::Relaxed)
}

// ------------------------------------------------------------------ tail

unsafe extern "C" fn tail_get<P: Plugin>(plugin: *const clap_plugin) -> u32 {
    current_tail::<P>(&Instance::<P>::from(plugin).shared)
}

// ------------------------------------------------------------------ gui

unsafe extern "C" fn gui_is_api_supported(_plugin: *const clap_plugin, api: *const c_char, floating: bool) -> bool {
    !floating && !api.is_null() && CStr::from_ptr(api) == CLAP_WINDOW_API_WIN32
}

unsafe extern "C" fn gui_preferred_api(_plugin: *const clap_plugin, api: *mut *const c_char, floating: *mut bool) -> bool {
    *api = CLAP_WINDOW_API_WIN32.as_ptr();
    *floating = false;
    true
}

unsafe extern "C" fn gui_create(plugin: *const clap_plugin, api: *const c_char, floating: bool) -> bool {
    gui_is_api_supported(plugin, api, floating)
}

unsafe extern "C" fn gui_destroy<P: Plugin>(plugin: *const clap_plugin) {
    let window = Instance::<P>::from(plugin).main().window.take();
    drop(window);
}

unsafe extern "C" fn gui_set_scale<P: Plugin>(plugin: *const clap_plugin, scale: f64) -> bool {
    if !scale.is_finite() || scale <= 0.0 { return false; }
    let this = Instance::<P>::from(plugin);
    let scale = scale as f32;
    let parent = {
        let mut main = this.main();
        if (main.scale - scale).abs() < 1e-3 { return true; }
        if main.window.is_none() {
            main.scale = scale;
            return true;
        }
        main.parent
    };
    // A move between monitors can change scale after set_parent. As in
    // VST3, create a child at the new zoom. Never hold Main across host calls.
    let size=mini_ui::constrain(this.shared.editor_size(mini_ui::DEFAULT_SIZE));
    let (w, h) = mini_ui::physical(size, scale);
    if let Some(request) = this.host_gui.as_ref().and_then(|g| g.request_resize) {
        if !request(this.host, w, h) { return false; }
    }
    let old = this.main().window.take();
    drop(old);
    // A host may have called set_size synchronously against the previous scale.
    this.shared.set_editor_size(size);
    this.main().scale = scale;
    attach::<P>(this, parent as *mut c_void)
}

fn logical(physical: (u32, u32), scale: f32) -> (u32, u32) {
    mini_ui::constrain(((physical.0 as f32 / scale).round() as u32, (physical.1 as f32 / scale).round() as u32))
}

unsafe extern "C" fn gui_get_size<P: Plugin>(plugin: *const clap_plugin, width: *mut u32, height: *mut u32) -> bool {
    let this = Instance::<P>::from(plugin);
    let (w, h) = mini_ui::physical(mini_ui::constrain(this.shared.editor_size(mini_ui::DEFAULT_SIZE)), this.main().scale);
    *width = w;
    *height = h;
    true
}

unsafe extern "C" fn gui_can_resize(_plugin: *const clap_plugin) -> bool {
    true
}

unsafe extern "C" fn gui_resize_hints(_plugin: *const clap_plugin, hints: *mut clap_gui_resize_hints) -> bool {
    *hints = clap_gui_resize_hints { can_resize_horizontally: true, can_resize_vertically: true, preserve_aspect_ratio: false, aspect_ratio_width: 0, aspect_ratio_height: 0 };
    true
}

unsafe extern "C" fn gui_adjust_size<P: Plugin>(plugin: *const clap_plugin, width: *mut u32, height: *mut u32) -> bool {
    let scale = Instance::<P>::from(plugin).main().scale;
    let (w, h) = mini_ui::physical(logical((*width, *height), scale), scale);
    *width = w;
    *height = h;
    true
}

unsafe extern "C" fn gui_set_size<P: Plugin>(plugin: *const clap_plugin, width: u32, height: u32) -> bool {
    let this = Instance::<P>::from(plugin);
    let main = this.main();
    match &main.window {
        Some(window) => window.set_size((width, height)),
        None => this.shared.set_editor_size(logical((width, height), main.scale)),
    }
    true
}

unsafe extern "C" fn gui_set_parent<P: Plugin>(plugin: *const clap_plugin, window: *const clap_window) -> bool {
    let this = Instance::<P>::from(plugin);
    if window.is_null() || (*window).api.is_null() || CStr::from_ptr((*window).api) != CLAP_WINDOW_API_WIN32 {
        return false;
    }
    attach::<P>(this, (*window).specific.win32)
}

fn attach<P: Plugin>(this: &Instance<P>, parent: *mut c_void) -> bool {
    let scale = this.main().scale;
    let host = ClapEdits { host: this.host, host_params: this.host_params, host_gui: this.host_gui, edits: this.edits.clone(), scale, _p: PhantomData::<P> };
    let frame = editor_frame::<P>(this.shared.clone(), Box::new(host));
    let window = mini_ui::open(parent, P::INFO.name_str(), scale, this.shared.clone(), frame);
    let mut main = this.main();
    main.parent = parent as usize;
    main.window = window;
    main.window.is_some()
}

unsafe extern "C" fn gui_set_transient(_plugin: *const clap_plugin, _window: *const clap_window) -> bool {
    false
}

unsafe extern "C" fn gui_suggest_title(_plugin: *const clap_plugin, _title: *const c_char) {}

unsafe extern "C" fn gui_show(_plugin: *const clap_plugin) -> bool {
    true
}

unsafe extern "C" fn gui_hide(_plugin: *const clap_plugin) -> bool {
    true
}

/// The editor's link to a CLAP host (UI thread).
struct ClapEdits<P> {
    host: *const clap_host,
    host_params: *const clap_host_params,
    host_gui: *const clap_host_gui,
    edits: Arc<Edits>,
    scale: f32,
    _p: PhantomData<P>,
}

impl<P: Plugin> ClapEdits<P> {
    fn send(&self, edit: Edit) {
        if let Ok(mut tx) = self.edits.tx.lock() {
            let _ = tx.push(edit);
        }
        unsafe {
            if let Some(flush) = self.host_params.as_ref().and_then(|p| p.request_flush) {
                flush(self.host);
            }
        }
    }
}

impl<P: Plugin> mini_ui::HostEdits for ClapEdits<P> {
    fn begin(&self, index: usize) {
        self.send(Edit::Begin(index as u32));
    }

    fn perform(&self, index: usize, normalized: f32) {
        self.send(Edit::Value(index as u32, to_clap(&P::PARAMS[index], normalized)));
    }

    fn end(&self, index: usize) {
        self.send(Edit::End(index as u32));
    }

    fn resize(&self, width: u32, height: u32) -> bool {
        let (w, h) = mini_ui::physical((width, height), self.scale);
        unsafe {
            match self.host_gui.as_ref().and_then(|g| g.request_resize) {
                Some(request) => request(self.host, w, h),
                None => false,
            }
        }
    }
}
