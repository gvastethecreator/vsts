//! The mini editor kit: an egui window inside the host's window (or on its own for previews),
//! the family theme and surfaces, controls bound to parameters, live-view helpers, and a
//! headless renderer for screenshots.

pub mod kit;
pub mod plot;
pub mod raster;
pub mod spectrum;
pub mod theme;

pub use egui;
pub use kit::{constrain, Brand, Control, Group, HostEdits, Kit, Layout, DEFAULT_SIZE, MAX_SIZE, MIN_SIZE};
pub use theme::Palette;

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use baseview::dpi::PhysicalSize;
use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId, TextStyle};
use egui_baseview::{EguiWindow, EguiWindowSettings};
use mini_core::Shared;
use raw_window_handle::{RawWindowHandle, Win32WindowHandle, WindowHandle};

/// Baseview builds the app on the window thread. The host callbacks inside
/// the frame are only invoked on that thread.
struct Editor {
    draw: Frame,
    pending: Arc<PendingSize>,
    scale: f32,
}

unsafe impl Send for Editor {}

impl egui_baseview::App for Editor {
    fn build(&mut self, ctx: egui::Context, frame: &mut egui_baseview::Frame) -> Result<(), baseview::HandlerError> {
        let native = frame.baseview_window().size().scale_factor as f32;
        ctx.set_zoom_factor(self.scale / native);
        setup(&ctx);
        Ok(())
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut egui_baseview::Frame) {
        let pending = self.pending.take();
        let wanted = (self.draw)(ui).map(|size| physical(size, self.scale));
        if let Some((w, h)) = wanted.or(pending) {
            let _ = frame.baseview_window().resize(PhysicalSize::new(w, h));
        }
        ui.ctx().request_repaint_after(Duration::from_millis(16));
    }
}

/// Draws one frame of a plugin editor. Returns a new logical size when the editor's own resize
/// handle asked for one and the host accepted it.
pub type Frame = Box<dyn FnMut(&mut egui::Ui) -> Option<(u32, u32)>>;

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
    _handle: baseview::Window,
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
    }
}

fn options(title: &str, (w, h): (u32, u32)) -> EguiWindowSettings {
    EguiWindowSettings::new().with_title(title).with_size(PhysicalSize::new(w, h))
}

pub fn physical((w, h): (u32, u32), scale: f32) -> (u32, u32) {
    ((w as f32 * scale).round() as u32, (h as f32 * scale).round() as u32)
}

/// Opens an editor inside `parent` at the host's `scale`, at the saved size.
pub fn open(parent: *mut c_void, title: &str, scale: f32, shared: Arc<Shared>, frame: Frame) -> Option<Window> {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let size = constrain(shared.editor_size(DEFAULT_SIZE));
    let pending = Arc::new(PendingSize::default());
    let editor = Editor { draw: frame, pending: pending.clone(), scale };
    let hwnd = std::num::NonZeroIsize::new(parent as isize)?;
    // The host owns this HWND until it detaches the child editor.
    let parent = unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))) };
    let settings = options(title, physical(size, scale)).with_parent(&parent).with_fallback_scale_factor(f64::from(scale));
    let handle = EguiWindow::create(settings, editor).ok()?;
    handle.show().ok()?;
    shared.editor_open.store(true, Ordering::Relaxed);
    Some(Window { _handle: handle, shared, pending, scale })
}

/// Runs an editor in a top-level window until it closes (previews).
pub fn run_blocking(title: &str, shared: Arc<Shared>, frame: Frame) {
    let size = constrain(shared.editor_size(DEFAULT_SIZE));
    let editor = Editor { draw: frame, pending: Arc::default(), scale: 1.0 };
    shared.editor_open.store(true, Ordering::Relaxed);
    if let Err(error) = EguiWindow::create(options(title, size), editor).and_then(|window| window.run_until_closed()) {
        eprintln!("preview failed: {error}");
    }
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
    ctx.global_style_mut(|style| {
        style.text_styles.insert(TextStyle::Body, FontId::new(12.0, FontFamily::Proportional));
        style.interaction.tooltip_delay = 0.8;
    });
}
