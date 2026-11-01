//! The mini editor kit: an egui window inside the host's window (or on its own for previews),
//! miniplay's surface palette in dark and light, knobs and switches bound to parameters, and
//! drawing helpers for the live views.

mod kit;
pub mod plot;
pub mod raster;
mod theme;

pub use egui_baseview::egui;
pub use kit::{HostEdits, Kit};
pub use theme::Palette;

use std::ffi::c_void;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use baseview::gl::GlConfig;
use baseview::{Size, WindowHandle, WindowOpenOptions, WindowScalePolicy};
use egui::{FontData, FontDefinitions, FontFamily, FontId, TextStyle};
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
    fn draw(&mut self, ctx: &egui::Context) {
        (self.0)(ctx);
    }
}

/// Draws one frame of a plugin editor into the whole window.
pub type Frame = Box<dyn FnMut(&egui::Context)>;

/// An open editor. Dropping it closes the window.
pub struct Window {
    handle: WindowHandle,
    shared: Arc<Shared>,
}

impl Drop for Window {
    fn drop(&mut self) {
        self.shared.editor_open.store(false, Ordering::Relaxed);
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

/// Opens an editor of logical `size` inside `parent` at the host's `scale`.
pub fn open(parent: *mut c_void, title: &str, size: (u32, u32), scale: f32, shared: Arc<Shared>, frame: Frame) -> Window {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let mut frame = UiThread(frame);
    shared.editor_open.store(true, Ordering::Relaxed);
    let handle = EguiWindow::open_parented(
        &Parent(parent),
        options(title, size, WindowScalePolicy::ScaleFactor(f64::from(scale))),
        Default::default(),
        (),
        |ctx, _queue, _state| setup(ctx),
        move |ctx, _queue, _state| {
            frame.draw(ctx);
            ctx.request_repaint_after(Duration::from_millis(16));
        },
    );
    Window { handle, shared }
}

/// Runs an editor in a top-level window until it closes (previews and screenshots).
pub fn run_blocking(title: &str, size: (u32, u32), shared: Arc<Shared>, frame: Frame) {
    let mut frame = UiThread(frame);
    shared.editor_open.store(true, Ordering::Relaxed);
    EguiWindow::open_blocking(
        options(title, size, WindowScalePolicy::ScaleFactor(1.0)),
        Default::default(),
        (),
        |ctx, _queue, _state| setup(ctx),
        move |ctx, _queue, _state| {
            frame.draw(ctx);
            ctx.request_repaint_after(Duration::from_millis(16));
        },
    );
    shared.editor_open.store(false, Ordering::Relaxed);
}

fn setup(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let faces: [(&str, &'static [u8]); 2] = [
        ("regular", include_bytes!("../assets/fonts/Inter-Regular-subset.ttf")),
        ("semibold", include_bytes!("../assets/fonts/Inter-SemiBold-subset.ttf")),
    ];
    for (name, bytes) in faces {
        fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
        fonts.families.insert(FontFamily::Name(name.into()), vec![name.to_owned()]);
    }
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "regular".to_owned());
    ctx.set_fonts(fonts);
    ctx.style_mut(|style| {
        style.text_styles.insert(TextStyle::Body, FontId::new(12.0, FontFamily::Proportional));
        style.interaction.tooltip_delay = 0.8;
    });
}
