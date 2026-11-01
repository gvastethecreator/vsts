# mini plugins

A family of VST3 and CLAP effects for miniplay and any DAW: reverb, delay, filter, compressor,
EQ, saturation and chorus/flanger. Windows x64.

## Layout

| Path | What |
|---|---|
| `crates/mini-dsp` | DSP building blocks: smoother, delay line, filters, all-pass, LFO, denormal guard |
| `crates/mini-core` | Parameters, saved state, audio-to-editor telemetry, block engine with bypass |
| `crates/mini-ui` | Editor kit: egui-baseview window, miniplay palette (dark/light), knobs, plot helpers, spectrum analyzer, headless renderer |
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
- Report latency with `Plugin::latency` when there is any; it stays fixed per sample rate (the engine delays
  the bypass path by it). Report a tail when output outlasts input.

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

### mini delay

- Reference: a tape echo (repeats that get darker and dirtier, with a little wow) and a clean
  modern stereo digital delay with ping-pong.
- Algorithm: two cubic-interpolated delay lines; the feedback path runs a 12 dB/oct low cut, a
  12 dB/oct high cut and a tanh saturator (Drive) on every repeat; the read head glides to a
  new time like a tape speed change; Modulation adds a slow wow, a slower random drift and a
  faint 6.5 Hz flutter. Normal, Ping-pong (mono in, repeats alternate) and Cross (stereo in,
  sides swap on every repeat).
- Measured against (tests in `plugins/mini-delay/src/dsp.rs`):

| Target | Published value | mini delay |
|---|---|---|
| Echoes on the grid | Synced delay = note length at the host tempo | first echo within 1 sample; 1/8D = 375 ms at 120 BPM, 450 ms at 100 BPM |
| Feedback is the repeat gain | Each repeat × Feedback | 1 kHz burst: repeat ratio within 0.02 of the setting |
| Tape repeats darken | Each pass through the playback/record path loses highs | the share of energy above 6 kHz falls on every repeat |
| Wow and flutter | Tape echo units specify a few tenths of a percent | peak pitch deviation 0.2–0.8 % at 100 % Modulation |
| No clicks when Time moves | The head glides (tape) instead of jumping | largest sample step on a 220 Hz sine stays below 0.08 during a 300→520 ms change |
| Runaway is tamed | Saturation limits self-oscillation | 100 % feedback with Drive stays under full scale |

### mini filter

- Reference: analog synthesizer filters. 12 dB/oct is a state-variable filter (smooth, a little
  bright); 24 and 48 dB/oct follow the transistor ladder (round, the bass thins as resonance
  rises). The DJ use follows a club mixer's sweep filter.
- Algorithm: zero-delay-feedback (topology-preserving) models: a state-variable filter, and a
  4-pole ladder with a tanh stage in its loop that bounds the resonance. Band-pass, high-pass and
  notch come from mixing the ladder's stage outputs. 48 dB/oct adds a second, non-resonant
  4-pole cascade. Drive is a tanh stage before the filter. The cutoff glides in octaves; the LFO
  moves it by up to ±3 octaves and the envelope follower by up to ±5.
- Measured against (tests in `plugins/mini-filter/src/dsp.rs`):

| Target | Published value | mini filter |
|---|---|---|
| Analog response | A TPT filter is the bilinear transform of its analog circuit (Zavalishin, *The Art of VA Filter Design*) | measured sines match the analog response within 0.5 dB, every type and slope, at 44.1 and 96 kHz |
| Slopes | 2, 4 and 8 poles: 12, 24 and 48 dB/oct | 12 and 24 within 1.5 dB at 8–16 × the cutoff; 48 is exactly twice the 24 dB drop |
| Ladder resonance | The peak sits on the cutoff and the passband falls as feedback rises (Moog ladder, 1 / (1 + k)) | peak on the cutoff, over 15 dB above the bass, bass down more than 3 dB at full resonance (half of the loss is given back) |
| Under control at the top | Ladder saturation limits self-oscillation | full resonance plus 24 dB Drive on a full-scale square stays bounded |
| No zipper noise | Cutoff moves are smooth | block-wise jumps between 300 Hz and 6 kHz give no sample step beyond the signal's own |
| Auto-wah and synced sweeps | The envelope opens the filter; a synced LFO follows the tempo | a burst opens it by more than 3.5 octaves and the release brings it back; 1 bar at 120 BPM peaks every 2 s |

### mini compressor

- Reference: a VCA bus compressor for "glue" (ratios 2 and 4, auto release) and a fast FET
  compressor for punch, on a clean modern digital base.
- Algorithm: feed-forward, with the gain computed in dB: the soft-knee static curve of
  Giannoulis, Massberg and Reiss, peak or RMS (10 ms) detection, a 12 dB/oct sidechain
  high-pass (off at 20 Hz) and stereo link. The gain reduction is smoothed in dB with the attack
  and release as time constants. Auto Release stretches the release up to 5 × as the reduction
  reaches 12 dB (program-dependent). Auto Makeup gives back the reduction at -12 dB.
- Latency: always 10 ms (480 samples at 48 kHz), the longest Lookahead. Lookahead only sets how
  far ahead the detector listens, so changing it never needs a host restart. Bypass keeps the
  same delay.
- Measured against (tests in `plugins/mini-compressor/src/dsp.rs`):

| Target | Published value | mini compressor |
|---|---|---|
| Static curve | Soft knee: 1:1 below, quadratic inside, 1:R above (Giannoulis et al., JAES 2012) | within 0.1 dB from -40 to 0 dB in; hard knee at 0 dB; RMS detection reads a sine's RMS |
| Attack and release | Time constants: 63 % (1 - 1/e) of the change in the set time | both within 5 % of the setting |
| Program-dependent release | VCA bus "auto" release: slower after deep reduction | Auto: recovery from 19 dB is over 1.8 × slower than from 3 dB; fixed: the same |
| Lookahead | The reduction is in place when the transient arrives; the latency is reported | 5 ms lookahead: over 95 % of the reduction at the step; latency exact, also when bypassed |
| Stereo link | Linked channels get the same reduction | 100 %: same dB on both; 0 %: each on its own |
| Auto Makeup | Loudness stays the same while Threshold moves | a -12 dB signal comes out within 0.05 dB at thresholds -30, -20 and -10 |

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
