# mini plugins

A family of VST3 and CLAP effects for miniplay and any DAW: reverb, delay, filter, compressor,
EQ, saturation and chorus/flanger. Windows x64.

## Layout

| Path | What |
|---|---|
| `crates/mini-dsp` | DSP building blocks: smoother, delay line, filters, all-pass, LFO, denormal guard |
| `crates/mini-core` | Parameters, saved state, audio-to-editor telemetry, block engine with bypass |
| `crates/mini-ui` | Editor kit: egui-baseview window, miniplay palette (dark/light), knobs, plot helpers, headless renderer |
| `crates/mini-plug` | Our VST3 and CLAP wrappers over the bindings, the `export!` macro, the preview |
| `plugins/*` | One crate per plugin: DSP, parameter table, editor |
| `xtask` | `cargo xtask bundle [plugin ...]` lays out `target/bundled/<name>.vst3` and `<name>.clap` |

## Work

- Tests: `cargo test -p mini-reverb` (and the shared crates).
- Editor preview: `cargo run -p mini-reverb --example preview` opens a window fed by a test signal.
- Screenshot: add `-- --shot file.png [--light] [key=value ...]`; it renders headless, no window.
- Host check: bundle, copy into a scratch folder, then run miniplay's worker:
  `lado-fx-worker smoke <plugin> --editor --editor-seconds 3`.

## Rules for every plugin

- The last parameter is `bypass`; the engine crossfades it. Never change parameter keys or ids.
- `Dsp::new` allocates; `process` never does. Per-sample smoothing; all times in samples from the
  sample rate. The engine sets flush-to-zero for each callback.
- Report latency when there is any (all current plugins have none) and a tail when output outlasts input.

## Notes

Dependency licenses, checked before use:

| Component | License |
|---|---|
| baseview (git rev 9a0b42c) | MIT OR Apache-2.0 |
| egui-baseview (git rev ec70c3f) | MIT |
| egui 0.31 | MIT OR Apache-2.0 |
| vst3 0.3 (bindings) | MIT OR Apache-2.0 |
| clap-sys 0.5 | MIT OR Apache-2.0 |
| rtrb, png | MIT OR Apache-2.0 |
| Inter font subsets (`crates/mini-ui/assets/fonts`) | SIL OFL 1.1 (`OFL.txt`) |

VST is a registered trademark of Steinberg Media Technologies GmbH.
