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
- Screenshot: add `-- --shot file.png [--dark|--light] [--surface flat|relief|console|layers] [--size WxH] [key=value ...]`;
  it renders headless, no window.
- Editor: spec 54. Parameter names are English
  automation names; other editor text is Spanish. Right-click the header for theme and surface.
- Host check: bundle, copy into a scratch folder, then run miniplay's worker:
  `lado-fx-worker smoke <plugin> --editor --editor-seconds 3`.

## Rules for every plugin

- The last parameter is `bypass`; the engine crossfades it. A parameter keyed `output` (dB) is applied
  by the engine too. Never change parameter keys or ids once released.
- `Plugin::PRESETS` and `Plugin::CARD` follow spec 54 (presets, rack card knobs).
- `Dsp::new` allocates; `process` never does. Per-sample smoothing; all times in samples from the
  sample rate. The engine sets flush-to-zero for each callback.
- Report latency when there is any (all current plugins have none) and a tail when output outlasts input.

## Sound references

Each plugin is modeled on a well-known class of effect (spec 54, "Reference sound"). We copy no
code, samples or presets. With no reference units to A/B, each one is checked against published
measurements, and the check is a unit test.

### mini reverb

- Reference: the classic algorithmic studio hall and plate programs, and today's modulated
  "lush" plug-in halls.
- Algorithm: pre-delay, two 4-stage all-pass diffusers, an 8-line feedback delay network with a
  Hadamard mix, per-line one-pole absorption filters set from the decay time (Jot), slow line
  modulation, then 12 dB/oct low and high cuts and mid/side width on the wet signal.
- Measured against (tests in `plugins/mini-reverb/src/dsp.rs`):

| Target | Published value | mini reverb |
|---|---|---|
| Decay is the RT60 | ISO 3382 T20 equals the set time | within 12 % at 0.8, 2.2 and 6 s, at 44.1, 48 and 96 kHz |
| Highs decay first | Concert halls (Beranek): RT 4 kHz ≈ 0.8–0.9 × mid; 8 kHz ≈ 0.5–0.7 × with air absorption | Damping 45 %: 4 kHz and 8 kHz fall inside both ranges |
| Dense, flutter-free onset | Normalized echo density reaches 1 (Gaussian) within ~100 ms (Abel and Huang) | under 100 ms at the defaults |
| Spacious tail | Late interaural cross-correlation of good halls < 0.3 (Beranek) | \|IACC\| < 0.3 at Width 100 %; 1.0 at Width 0 % |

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
