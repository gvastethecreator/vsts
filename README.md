# mini plugins

Seven VST3 and CLAP effects for GOAT Music Player and any Windows DAW.

![The mini delay editor, with each echo drawn as a ripple over the beats](docs/delay.png)

| Effect | What it does |
|---|---|
| mini reverb | Rooms, plates and halls, with freeze and ducking |
| mini delay | Stereo echo with sync, ping-pong, cross-feedback and ducking |
| mini filter | Low-pass, band-pass, high-pass and notch, with an LFO and an envelope |
| mini compressor | Peak or RMS compression with lookahead and sidechain filter |
| mini EQ | Six bands that keep their shape near the top of the range |
| mini saturation | Tape, tube, soft clip, hard clip and fold, with oversampling |
| mini chorus | Chorus, flanger and vibrato |

## Install

You need 64-bit Windows, [Rust](https://rustup.rs) with the MSVC build tools, and a host that loads
VST3 or CLAP. There is no ready-made download yet, so build the effects first:

```
cargo xtask bundle
```

Then copy them from `target\bundled` and scan for plugins in your host:

| Format | Copy | To |
|---|---|---|
| VST3 | each `mini-*.vst3` folder | `C:\Program Files\Common Files\VST3` |
| CLAP | each `mini-*.clap` file | `C:\Program Files\Common Files\CLAP` |

You only need one format. Close the host before you replace an installed version.

## Use the editor

Open the wordmark for About, its animated scene, Reduce motion and the language switch. Windows
animation preferences take precedence. The editor opens in Spanish on a Spanish Windows and in
English on any other. Choose Español or English in About to change it. Windows keeps that choice for
every MINI editor the next time it opens. Sessions never store it. The editor stays black. Theme
and surface fields still round-trip through existing sessions. Automation names remain in English.

Drag the graph or use Tab, the arrow keys and Shift for fine steps. Click a value to enter a number
and unit. Enter applies it and Escape cancels it. Double-click a slider to reset. More shows the
remaining controls. In EQ, press 1–6 to select a band. Solo ends when you close More.

The strip keeps up to four seconds of input while the editor is open. Select a hit to isolate it,
then choose Whole phrase to return. Pause the host before listening. Play sends the processed cue
to the default Windows output. Difference plays the change from the latency-aligned input. Escape
stops the cue in the main view. This path has its own engine, never writes into the host buffers
and never saves recordings in a session. An unavailable audio device leaves the host playing normally.

## Development

### Layout

| Path | What |
|---|---|
| `crates/mini-dsp` | DSP building blocks: smoother, delay line, filters, all-pass, LFO, denormal guard |
| `crates/mini-core` | Parameters, saved state, audio-to-editor telemetry, block engine with bypass |
| `crates/mini-ui` | Huella editor, egui-baseview window, spectrum analyzer and headless renderer |
| `crates/mini-plug` | Our VST3 and CLAP wrappers over the bindings, the `export!` macro, the preview |
| `plugins/*` | One crate per plugin: DSP, parameter table, editor |
| `xtask` | `cargo xtask bundle [plugin ...]` lays out `target/bundled/<name>.vst3` and `<name>.clap` |

### Work

- Tests: `cargo test --workspace --locked` (or replace `--workspace` with `-p mini-<plugin>`).
- Bundle some effects only: `cargo xtask bundle mini-reverb mini-delay`.
- Set `CARGO_TARGET_DIR` to put builds and the `bundled` folder on another drive.
- Editor preview: `cargo run -p mini-reverb --example preview-reverb` opens a window fed by a test signal.
- For a headless screenshot, add `-- --shot file.png [--size WxH] [key=value ...]` to the preview command.
- Host check: bundle, then run GOAT's worker on the bundle or a copy in a test folder:
  `lado-fx-worker smoke <plugin> --editor --editor-seconds 3`. This runs in a separate process.
  A successful check does not add the plugin to the player. GOAT scans the folders in its effect settings.

### Rules for every plugin

- The last parameter is `bypass`; the engine crossfades it. A parameter keyed `output` (dB) is applied
  by the engine too. Never change parameter keys, order or ids once released:
  `saved-format.txt` in each plugin pins them and its test fails on any difference.
- `Dsp::new` allocates; `process` never does. Per-sample smoothing; all times in samples from the
  sample rate. The engine sets flush-to-zero for each callback.
- Report latency with `Plugin::latency(params, rate)`. The engine keeps the latency it was activated with
  (`Ctx::latency`, also the bypass delay); when the parameters want another one the wrappers ask the host
  for a restart. Report a tail when output outlasts input.

Sound references, algorithms and measurements are in [docs/measurements.md](docs/measurements.md).

## License

[MIT](LICENSE). Dependencies keep their own licenses:

| Component | License |
|---|---|
| baseview 0.4 | MIT OR Apache-2.0 |
| egui-baseview 0.10 | MIT OR Apache-2.0 |
| egui 0.38 | MIT OR Apache-2.0 |
| vst3 0.3 (bindings) | MIT OR Apache-2.0 |
| clap-sys 0.6 | MIT OR Apache-2.0 |
| rtrb, png, windows-sys | MIT OR Apache-2.0 |
| raw-window-handle | MIT OR Apache-2.0 OR Zlib |
| Inter font subsets (`crates/mini-ui/assets/fonts`) | SIL OFL 1.1 (`OFL.txt`) |

VST is a registered trademark of Steinberg Media Technologies GmbH.
