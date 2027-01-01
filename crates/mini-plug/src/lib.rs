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

pub use mini_core::{self, Ctx, Dsp, Kind, ParamDef, Preset, Shared, Unit};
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
    /// The word after "mini" in the editor header ("reverb").
    pub short_name: &'static str,
    /// The plugin's accent for dark and for light (0xRRGGBB).
    pub accent: (u32, u32),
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
    /// Factory presets: plain values over the defaults.
    const PRESETS: &'static [Preset];
    /// Parameter keys for miniplay's compact rack card, in order.
    const CARD: &'static [&'static str];
    type Dsp: Dsp;
    /// Editor-side state that lives as long as one open editor (histories, smoothed spectra).
    type View: Default + 'static;

    /// Samples of output after the input goes silent, for the current plain values.
    fn tail(_params: &[f32], _sample_rate: f32) -> u32 {
        0
    }

    /// Parameter whose host automation can change latency while the engine is active.
    const LATENCY_PARAM: Option<usize> = None;

    /// Samples of latency for the current plain values. The engine keeps the value it was
    /// activated with; when the parameters ask for another one, the wrappers ask the host for a
    /// restart (CLAP request_restart, VST3 restartComponent with kLatencyChanged).
    fn latency(_params: &[f32], _sample_rate: f32) -> u32 {
        0
    }

    /// Draws one editor frame.
    fn editor(view: &mut Self::View, kit: &Kit, ui: &mut egui::Ui);
}

// Stack space for one value or automation cursor per parameter.
const MAX_PARAMS: usize = 64;

pub(crate) fn current_tail<P: Plugin>(shared: &Shared) -> u32 {
    let mut values = [0.0f32; MAX_PARAMS];
    let n = shared.defs.len().min(values.len());
    shared.plain_values(&mut values[..n]);
    P::tail(&values[..n], shared.sample_rate())
}

pub(crate) fn current_latency<P: Plugin>(shared: &Shared, sample_rate: f32) -> u32 {
    let mut values = [0.0f32; MAX_PARAMS];
    let n = shared.defs.len().min(values.len());
    shared.plain_values(&mut values[..n]);
    P::latency(&values[..n], sample_rate)
}

/// The frame closure for an editor of `P`.
pub(crate) fn editor_frame<P: Plugin>(shared: Arc<Shared>, host: Box<dyn mini_ui::HostEdits>) -> mini_ui::Frame {
    let mut view = P::View::default();
    Box::new(move |root| {
        let kit = Kit { shared:&shared,host:&*host,presets:P::PRESETS };
        root.style_mut().visuals = egui::Visuals::dark();
        let mut wanted = None;
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(root, |ui| {
            P::editor(&mut view, &kit, ui);
            if let Some(size) = kit.resize_handle(ui) {
                if size != shared.editor_size(mini_ui::DEFAULT_SIZE) && host.resize(size.0, size.1) {
                    shared.set_editor_size(size);
                    wanted = Some(size);
                }
            }
        });
        wanted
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

        /// Saved sessions and host automation depend on `saved-format.txt`: plugin ids, then each
        /// parameter in host-id order with its key and mapping. A difference breaks them.
        #[cfg(test)]
        #[test]
        fn saved_sessions_keep_loading() {
            let info = <$plugin as $crate::Plugin>::INFO;
            let mut now = ::std::format!("clap {}\nvst3 {}\n", info.clap_id.to_str().unwrap(), info.vst3_id.escape_ascii());
            for (id, def) in <$plugin as $crate::Plugin>::PARAMS.iter().enumerate() {
                now += &::std::format!("{id} {} {:?}\n", def.key, def.kind);
            }
            let saved = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/saved-format.txt")).replace('\r', "");
            assert!(now == saved, "the saved format changed; it is now:\n{now}");
        }
    };
}
