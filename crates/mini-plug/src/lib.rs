//! The mini plugins' VST3 and CLAP layer: one generic wrapper per format over the bindings, an
//! export macro, and a preview window for development and screenshots.
//!
//! A plugin crate implements [`Plugin`] and calls [`export!`].

pub mod clap;
mod events;
pub mod preview;
pub mod vst3;

use std::ffi::CStr;
use std::sync::Arc;

pub use mini_core::{self, Dsp, Kind, ParamDef, Shared, Unit};
pub use mini_ui::{self, egui, Kit};

pub const VENDOR: &str = "GVASTE";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Info {
    /// Shown in hosts ("mini reverb").
    pub name: &'static CStr,
    /// Reverse-DNS CLAP id. Never change it once released.
    pub clap_id: &'static CStr,
    /// VST3 class id. Never change it once released.
    pub vst3_id: [u8; 16],
    pub description: &'static CStr,
    pub clap_features: &'static [&'static CStr],
    /// VST3 sub-categories ("Fx|Reverb").
    pub vst3_category: &'static str,
    /// The plugin's accent colour (0xRRGGBB).
    pub accent: u32,
    /// Logical editor size.
    pub size: (u32, u32),
}

impl Info {
    pub fn name_str(&self) -> &'static str {
        self.name.to_str().unwrap_or("mini")
    }
}

pub trait Plugin: 'static {
    const INFO: Info;
    /// The parameters, in host-id order. The last one must be [`ParamDef::BYPASS`].
    const PARAMS: &'static [ParamDef];
    type Dsp: Dsp;
    /// Editor-side state that lives as long as one open editor (histories, smoothed spectra).
    type View: Default + 'static;

    /// Samples of output after the input goes silent, for the current plain values.
    fn tail(_params: &[f32], _sample_rate: f32) -> u32 {
        0
    }

    /// Draws the editor body (below the shared header) into `body`.
    fn editor(view: &mut Self::View, kit: &Kit, ui: &mut egui::Ui, body: egui::Rect);
}

pub(crate) fn current_tail<P: Plugin>(shared: &Shared) -> u32 {
    let mut values = [0.0f32; 64];
    let n = shared.defs.len().min(values.len());
    shared.plain_values(&mut values[..n]);
    P::tail(&values[..n], shared.sample_rate())
}

/// The frame closure for an editor of `P`.
pub(crate) fn editor_frame<P: Plugin>(shared: Arc<Shared>, host: Box<dyn mini_ui::HostEdits>) -> mini_ui::Frame {
    let mut view = P::View::default();
    Box::new(move |ctx| {
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
            let kit = Kit::new(&shared, &*host, P::INFO.accent);
            let body = kit.frame(ui, P::INFO.name_str());
            P::editor(&mut view, &kit, ui, body);
        });
    })
}

/// Exports the VST3 and CLAP entry points for a plugin type.
#[macro_export]
macro_rules! export {
    ($plugin:ty) => {
        #[no_mangle]
        pub extern "system" fn GetPluginFactory() -> *mut ::std::ffi::c_void {
            $crate::vst3::factory::<$plugin>()
        }

        #[no_mangle]
        pub extern "system" fn InitDll() -> bool {
            true
        }

        #[no_mangle]
        pub extern "system" fn ExitDll() -> bool {
            true
        }

        static MINI_CLAP: ::std::sync::OnceLock<$crate::clap::Factory> = ::std::sync::OnceLock::new();

        unsafe extern "C" fn mini_clap_get_factory(id: *const ::std::ffi::c_char) -> *const ::std::ffi::c_void {
            $crate::clap::get_factory::<$plugin>(&MINI_CLAP, id)
        }

        #[allow(non_upper_case_globals)]
        #[no_mangle]
        pub static clap_entry: $crate::clap::sys::entry::clap_plugin_entry = $crate::clap::entry(mini_clap_get_factory);
    };
}
