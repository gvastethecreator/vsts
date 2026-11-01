//! The mini editor kit: an egui window inside the host's window (or on its own for previews),
//! the family theme and surfaces, controls bound to parameters, live-view helpers, and a
//! headless renderer for screenshots.

pub mod kit;
pub mod plot;
pub mod raster;
pub mod spectrum;
pub mod theme;

pub use egui_baseview::egui;
pub use kit::{constrain, Brand, Control, Group, HostEdits, Kit, Layout, DEFAULT_SIZE, MAX_SIZE, MIN_SIZE};
pub use theme::Palette;

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use baseview::gl::GlConfig;
use baseview::{PhySize, Size, WindowHandle, WindowOpenOptions, WindowScalePolicy};
use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId, TextStyle};
use egui_baseview::EguiWindow;
use mini_core::Shared;
use raw_window_handle::{HasRawWindowHandle, RawWindowHandle};

/// A host's window (an HWND on Windows), as the plugin formats hand it over.
struct Parent(*mut c_void);

unsafe impl HasRawWindowHandle for Parent {
    fn raw_window_handle(&self) -> RawWindowHandle {
        let mut handle = raw_window_handle::Win32WindowHandle::empty();
        handle.hwnd = self.0;
        RawWindowHandle::Win32(handle)
    }
}

/// Moves the frame closure onto the window thread. Child-window messages run on the host's UI
/// thread, where the host interfaces in the closure may be called.
struct UiThread<T>(T);
unsafe impl<T> Send for UiThread<T> {}

impl UiThread<Frame> {
    // A method call captures the whole wrapper (not just its field) in the closure.
    fn draw(&mut self, ctx: &egui::Context) -> Option<(u32, u32)> {
        (self.0)(ctx)
    }
}

/// Draws one frame of a plugin editor. Returns a new logical size when the editor's own resize
/// handle asked for one and the host accepted it.
pub type Frame = Box<dyn FnMut(&egui::Context) -> Option<(u32, u32)>>;

/// A physical size the host set, for the next frame to apply (0 = none).
#[derive(Default)]
struct PendingSize(AtomicU64);

impl PendingSize {
    fn set(&self, (w, h): (u32, u32)) {
        self.0.store((u64::from(w) << 32) | u64::from(h), Ordering::Relaxed);
    }

    fn take(&self) -> Option<(u32, u32)> {
        let v = self.0.swap(0, Ordering::Relaxed);
        (v != 0).then(|| ((v >> 32) as u32, v as u32))
    }
}

/// Black or white text, whichever reads better on `fill`.
pub fn on_accent(fill: Color32) -> Color32 {
    let l = 0.2126 * f32::from(fill.r()) + 0.7152 * f32::from(fill.g()) + 0.0722 * f32::from(fill.b());
    if l > 150.0 { Color32::BLACK } else { Color32::WHITE }
}

/// An open editor. Dropping it closes the window.
pub struct Window {
    handle: WindowHandle,
    shared: Arc<Shared>,
    pending: Arc<PendingSize>,
    scale: f32,
}

impl Window {
    /// The host resized the window (physical pixels).
    pub fn set_size(&self, physical: (u32, u32)) {
        let logical = constrain(((physical.0 as f32 / self.scale).round() as u32, (physical.1 as f32 / self.scale).round() as u32));
        self.shared.set_editor_size(logical);
        self.pending.set(physical);
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.shared.editor_open.store(false, Ordering::Relaxed);
        self.shared.audition.store(0, Ordering::Relaxed);
        self.handle.close();
    }
}

fn options(title: &str, (w, h): (u32, u32), scale: WindowScalePolicy) -> WindowOpenOptions {
    WindowOpenOptions {
        title: title.into(),
        size: Size::new(f64::from(w), f64::from(h)),
        scale,
        gl_config: Some(GlConfig { version: (3, 2), red_bits: 8, green_bits: 8, blue_bits: 8, alpha_bits: 8, depth_bits: 24, stencil_bits: 8, samples: None, srgb: true, double_buffer: true, vsync: true, ..Default::default() }),
    }
}

pub fn physical((w, h): (u32, u32), scale: f32) -> (u32, u32) {
    ((w as f32 * scale).round() as u32, (h as f32 * scale).round() as u32)
}

/// Opens an editor inside `parent` at the host's `scale`, at the saved size.
pub fn open(parent: *mut c_void, title: &str, scale: f32, shared: Arc<Shared>, frame: Frame) -> Window {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let size = constrain(shared.editor_size(DEFAULT_SIZE));
    let pending = Arc::new(PendingSize::default());
    let mut frame = UiThread(frame);
    let frame_pending = pending.clone();
    shared.editor_open.store(true, Ordering::Relaxed);
    let handle = EguiWindow::open_parented(
        &Parent(parent),
        options(title, size, WindowScalePolicy::ScaleFactor(f64::from(scale))),
        Default::default(),
        (),
        |ctx, _queue, _state| setup(ctx),
        move |ctx, queue, _state| {
            if let Some((w, h)) = frame_pending.take() {
                queue.resize(PhySize::new(w, h));
            }
            if let Some(wanted) = frame.draw(ctx) {
                let (w, h) = physical(wanted, scale);
                queue.resize(PhySize::new(w, h));
            }
            ctx.request_repaint_after(Duration::from_millis(16));
        },
    );
    Window { handle, shared, pending, scale }
}

/// Runs an editor in a top-level window until it closes (previews).
pub fn run_blocking(title: &str, shared: Arc<Shared>, frame: Frame) {
    let size = constrain(shared.editor_size(DEFAULT_SIZE));
    let mut frame = UiThread(frame);
    shared.editor_open.store(true, Ordering::Relaxed);
    EguiWindow::open_blocking(
        options(title, size, WindowScalePolicy::ScaleFactor(1.0)),
        Default::default(),
        (),
        |ctx, _queue, _state| setup(ctx),
        move |ctx, queue, _state| {
            if let Some((w, h)) = frame.draw(ctx) {
                queue.resize(PhySize::new(w, h));
            }
            ctx.request_repaint_after(Duration::from_millis(16));
        },
    );
    shared.editor_open.store(false, Ordering::Relaxed);
    shared.audition.store(0, Ordering::Relaxed);
}

/// Segoe UI from Windows (miniplay's face, with Spanish accents and symbols); the bundled Inter
/// subset when it is missing.
fn faces() -> [(&'static str, std::borrow::Cow<'static, [u8]>); 2] {
    let fonts = std::env::var("WINDIR").map(|w| std::path::Path::new(&w).join("Fonts")).ok();
    let system = |file: &str| fonts.as_ref().and_then(|d| std::fs::read(d.join(file)).ok());
    match (system("segoeui.ttf"), system("seguisb.ttf")) {
        (Some(regular), Some(semibold)) => [("regular", regular.into()), ("semibold", semibold.into())],
        _ => [
            ("regular", include_bytes!("../assets/fonts/Inter-Regular-subset.ttf").as_slice().into()),
            ("semibold", include_bytes!("../assets/fonts/Inter-SemiBold-subset.ttf").as_slice().into()),
        ],
    }
}

pub(crate) fn setup(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in faces() {
        let data = match bytes {
            std::borrow::Cow::Borrowed(b) => FontData::from_static(b),
            std::borrow::Cow::Owned(v) => FontData::from_owned(v),
        };
        fonts.font_data.insert(name.to_owned(), Arc::new(data));
        fonts.families.insert(FontFamily::Name(name.into()), vec![name.to_owned()]);
    }
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "regular".to_owned());
    ctx.set_fonts(fonts);
    ctx.style_mut(|style| {
        style.text_styles.insert(TextStyle::Body, FontId::new(12.0, FontFamily::Proportional));
        style.interaction.tooltip_delay = 0.8;
    });
}
