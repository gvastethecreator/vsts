//! Native Huella editor and the headless preview renderer.

pub mod huella;
pub mod kit;
pub mod plot;
pub mod raster;
pub mod spectrum;

pub use egui;
pub use kit::{constrain, HostEdits, Kit, DEFAULT_SIZE, MAX_SIZE, MIN_SIZE};

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use baseview::dpi::PhysicalSize;
use egui::{FontData, FontDefinitions, FontFamily, FontId, TextStyle};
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
    fn build(&mut self, ctx: egui::Context, _frame: &mut egui_baseview::Frame) -> Result<(), baseview::HandlerError> {
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        setup(&ctx);
        Ok(())
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut egui_baseview::Frame) {
        let pending = self.pending.take();
        let wanted = (self.draw)(ui).map(|size| physical(size, self.scale));
        if let Some((w, h)) = wanted.or(pending) {
            // Defer until run_ui releases egui-baseview's mutable app borrow.
            // A synchronous HWND resize can re-enter the backend here.
            let points = egui::vec2(w as f32, h as f32) / ui.ctx().pixels_per_point();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(points));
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
        self.shared.set_editor_size(logical(physical, self.scale));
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

/// The editor size for a physical window size, within the allowed range. Reverses [`physical`].
pub fn logical((w, h): (u32, u32), scale: f32) -> (u32, u32) {
    constrain(((w as f32 / scale).round() as u32, (h as f32 / scale).round() as u32))
}

/// Opens an editor inside `parent` at the host's `scale`, at the saved size.
pub fn open(parent: *mut c_void, title: &str, scale: f32, shared: Arc<Shared>, frame: Frame) -> Option<Window> {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let size = constrain(shared.editor_size(DEFAULT_SIZE));
    let pending = Arc::new(PendingSize::default());
    let editor = Editor { draw: frame, pending: pending.clone(), scale };
    let hwnd = std::num::NonZeroIsize::new(parent as isize)?;
    // Set zoom before the first frame. Setting it in App::build would
    // make egui-baseview resize the physical child a second time on HiDPI.
    // The host owns this HWND until it detaches the child editor.
    let dpi = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(parent) };
    let native = if dpi == 0 { scale } else { dpi as f32 / 96.0 };
    let parent = unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))) };
    let settings = options(title, physical(size, scale)).with_zoom_factor(scale / native).with_parent(&parent).with_fallback_scale_factor(f64::from(scale));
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

pub(crate) fn setup(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (name, bytes) in [
        ("regular", include_bytes!("../assets/fonts/Inter-Regular-subset.ttf").as_slice()),
        ("medium", include_bytes!("../assets/fonts/Inter-Medium-subset.ttf").as_slice()),
        ("semibold", include_bytes!("../assets/fonts/Inter-SemiBold-subset.ttf").as_slice()),
    ] {
        fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
        let mut family = fallback.clone();
        family.insert(0, name.to_owned());
        fonts.families.insert(FontFamily::Name(name.into()), family);
    }
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "regular".to_owned());
    ctx.set_fonts(fonts);
    ctx.global_style_mut(|style| {
        style.text_styles.insert(TextStyle::Body, FontId::new(12.0, FontFamily::Proportional));
        style.interaction.tooltip_delay = 0.8;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_sizes_survive_every_windows_scale() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            for w in MIN_SIZE.0..=MAX_SIZE.0 {
                let size = (w, MIN_SIZE.1 + (w - MIN_SIZE.0) * 5 / 8);
                assert_eq!(logical(physical(size, scale), scale), size, "at {scale}");
            }
        }
    }
}
