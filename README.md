# mini plugins

A family of VST3 and CLAP effects for GOAT Music Player and any DAW: reverb, delay, filter, compressor,
EQ, saturation and chorus/flanger. Windows x64.

## Layout

| Path | What |
|---|---|
| `crates/mini-dsp` | DSP building blocks: smoother, delay line, filters, all-pass, LFO, denormal guard |
| `crates/mini-core` | Parameters, saved state, audio-to-editor telemetry, block engine with bypass |
| `crates/mini-ui` | Huella editor, egui-baseview window, spectrum analyzer and headless renderer |
| `crates/mini-plug` | Our VST3 and CLAP wrappers over the bindings, the `export!` macro, the preview |
| `plugins/*` | One crate per plugin: DSP, parameter table, editor |
| `xtask` | `cargo xtask bundle [plugin ...]` lays out `target/bundled/<name>.vst3` and `<name>.clap` |

## Work

- Tests: `cargo test --workspace --locked` (or replace `--workspace` with `-p mini-<plugin>`).
- Set `CARGO_TARGET_DIR` to put builds and the `bundled` folder on another drive.
- Editor preview: `cargo run -p mini-reverb --example preview-reverb` opens a window fed by a test signal.
- For a headless screenshot, add `-- --shot file.png [--size WxH] [key=value ...]` to the preview command.
- Host check: bundle, then run GOAT's worker on the bundle or a copy in a test folder:
  `lado-fx-worker smoke <plugin> --editor --editor-seconds 3`. This runs in a separate process.
  A successful check does not add the plugin to the player. GOAT scans the folders in its effect settings.

## Huella editor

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

## Rules for every plugin

- The last parameter is `bypass`; the engine crossfades it. A parameter keyed `output` (dB) is applied
  by the engine too. Never change parameter keys or ids once released.
- `Plugin::PRESETS` and `Plugin::CARD` follow spec 54 (presets, rack card knobs).
- `Dsp::new` allocates; `process` never does. Per-sample smoothing; all times in samples from the
  sample rate. The engine sets flush-to-zero for each callback.
- Report latency with `Plugin::latency(params, rate)`. The engine keeps the latency it was activated with
  (`Ctx::latency`, also the bypass delay); when the parameters want another one the wrappers ask the host
  for a restart. Report a tail when output outlasts input.

## Sound references

Each plugin is modeled on a well-known class of effect (spec 54, "Reference sound"). We copy no
code, samples or presets. Each one is checked against published measurements, and the check is a
unit test. Where an installed kiloHearts effect matches the class, it was also measured
read-only in miniplay's host (`.scratch/hostcheck`, `params` and `ir` modes) and compared.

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
| Against kHs Reverb: level | Impulse response in miniplay's host, 100 % wet: wet energy -4.9, -3.0, -1.7 dB at 2, 4, 8 s | -4.9, -3.0, -1.7 dB (the wet level rises 1.6 dB per doubling of Decay, like a room); equal-power Mix like kHs |
| Against kHs Reverb: color | kHs at its default Dampen: RT 4 kHz / 250 Hz = 0.55, dense after 270 ms | mini keeps the hall targets above (0.82 at Damping 45 %, dense within 100 ms); more Damping darkens it toward kHs |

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
| Against kHs Delay | Impulse response in miniplay's host (200 ms, 100 % wet) | same echo times; repeats fall by the feedback (kHs exactly 6.02 dB at 50 %; mini 6.6 dB on an impulse with the filters wide open, exact on midrange tones). kHs darkens only with negative Tone, mini by default (High Cut 6 kHz, tape style). Mix is linear like kHs: 50 % gives dry and wet at -6 dB |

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
| Ladder resonance | The peak sits on the cutoff and the passband falls as feedback rises (Moog ladder, 1 / (1 + k)) | peak on the cutoff, over 15 dB above the bass; bass down 1 to 4 dB at full resonance, as the measured reference |
| Under control at the top | Ladder saturation limits self-oscillation | full resonance plus 24 dB Drive on a full-scale square stays bounded |
| No zipper noise | Cutoff moves are smooth | block-wise jumps between 300 Hz and 6 kHz give no sample step beyond the signal's own |
| Against kHs Ladder Filter | Measured in miniplay's host (impulse response, 44.1 kHz, 1 kHz cutoff, read-only) | within 0.4 dB from 30 Hz to 10 kHz at 0, 50 and 90 % resonance (k = 3.9 × Resonance, makeup (1 + k)^0.85, loop tanh with 3× headroom) |
| Auto-wah and synced sweeps | The envelope opens the filter; a synced LFO follows the tempo | a burst opens it by more than 3.5 octaves and the release brings it back; 1 bar at 120 BPM peaks every 2 s |

### mini compressor

- Reference: a VCA bus compressor for "glue" (ratios 2 and 4, auto release) and a fast FET
  compressor for punch, on a clean modern digital base.
- Algorithm: feed-forward, with the gain computed in dB: the soft-knee static curve of
  Giannoulis, Massberg and Reiss, peak or RMS (10 ms) detection, a 12 dB/oct sidechain
  high-pass (off at 20 Hz) and stereo link. The detector holds each peak for 50 ms, then falls in
  10 ms, so the gain stays still inside a bass cycle. The gain reduction is smoothed in dB: two
  attack stages (a soft onset) and one release stage. Auto Release stretches the release up to
  5 × as the reduction reaches 12 dB (program-dependent). Auto Makeup gives back the reduction at
  -12 dB. Hold and stages follow measurements of kHs Compressor.
- Latency: Lookahead (0 to 10 ms). A new Lookahead asks the host for a restart (CLAP
  request_restart, VST3 restartComponent with kLatencyChanged); until the host restarts, the
  engine keeps its old latency and the detector looks ahead by at most that much. Bypass keeps
  the same delay. Checked in miniplay's host (lado-fx at dcbbd04): 0, 5, 10, 0 ms report 0, 240,
  480, 0 frames in CLAP and VST3; smoke and chain-smoke pass.
- Measured against (tests in `plugins/mini-compressor/src/dsp.rs`):

| Target | Published value | mini compressor |
|---|---|---|
| Static curve | Soft knee: 1:1 below, quadratic inside, 1:R above (Giannoulis et al., JAES 2012) | within 0.1 dB from -40 to 0 dB in; hard knee at 0 dB; RMS detection reads a sine's RMS |
| Attack and release | kHs Compressor measured in miniplay's host (1 kHz steps, 63 % of the change) | attack 10 ms: 18–30 ms (kHs 25); release 100 ms: 135–185 ms (kHs 159). Measured at 30/100/500 ms release: 86/156/534 ms against kHs 85/159/546 |
| Clean bass under reduction | kHs: -84 dB THD on a -6 dB, 100 Hz sine with 10 dB of reduction | below -70 dB in the test (-164 dB measured); before the hold it was -47 dB |
| Static curve against kHs | Same settings, 1 kHz sine sweep from -40 to 0 dB | within 0.7 dB; kHs has a small knee above the threshold (about 1.3 dB) |
| Program-dependent release | VCA bus "auto" release: slower after deep reduction | Auto: recovery from 19 dB is over 1.8 × slower than from 3 dB; fixed: the same |
| Lookahead | The reduction is in place when the transient arrives; the latency is reported | 5 ms lookahead: over 95 % of the reduction at the step; latency equals Lookahead (0 and 5 ms), also when bypassed |
| Stereo link | Linked channels get the same reduction | 100 %: same dB on both; 0 %: each on its own |
| Auto Makeup | Loudness stays the same while Threshold moves | a -12 dB signal comes out within 0.05 dB at thresholds -30, -20 and -10 |

### mini EQ

- Reference: a modern digital parametric EQ that matches the curve of an analog EQ (no
  "cramped" bells near Nyquist), with the wide, musical shelves of classic console EQs.
- Algorithm: six minimum-phase bands designed as matched biquads (M. Vicanek, *Matched Second
  Order Digital Filters*, 2016): poles by impulse invariance from the analog poles, zeros chosen
  so the magnitude equals the analog one at DC, Nyquist and the band frequency. Cuts of a bell or
  shelf are the exact reciprocal of the boost (better poles). Low cuts keep a true double zero
  at DC, notches keep their zeros on the unit circle. Cuts are 12, 24 or 48 dB/oct (Butterworth
  sections, Q on the last). Coefficients and state are f64. Frequency, gain and Q glide;
  turning a band on or off, or changing its type, fades it out and in with a raised cosine.
  Scale multiplies every gain. Solo (editor only, never saved) plays the band's region.
- Measured against (tests in `plugins/mini-eq/src/dsp.rs`):

| Target | Published value | mini EQ |
|---|---|---|
| No cramping near Nyquist | A cookbook (bilinear) bell at 15 kHz, +12 dB, Q 1 misses the analog curve by 7.2 dB at 44.1 kHz | within 1.2 dB at 44.1 kHz and 0.3 dB at 96 kHz, boost and cut, 100 Hz–20 kHz; the peak is exact at both |
| Against kHs Filter (Peak) | Measured in miniplay's host: +12 dB, Q 1 at 15 kHz, 44.1 kHz | kHs cramps (+1.1 dB at 20 kHz, analog +8.6); mini EQ gives +7.9 |
| Analog shapes | Each band type follows its analog prototype | every type and slope within 0.4 dB at 48 kHz (stopbands only need depth); shelves reach their gain; cuts fall at 12, 24 and 48 dB/oct |
| The curve is the sound | The drawn curve comes from the real coefficients | measured sines match the drawn curve within 0.15 dB at Scale 0, 100 and 200 % |
| No clicks | Moving or switching a band is smooth | frequency jumps, on/off and type changes on a 300 Hz sine never bend the wave more than the sine itself does |
| Solo | You hear only the band | a bell's Solo keeps its frequency and drops 4 kHz by more than 15 dB |

### mini saturation

- References by Shape: Tape is soft, symmetric saturation that compresses the highs first, like a
  tape machine pushed a little; Tube is an asymmetric triode-style curve (even harmonics, a warm
  low end); Soft Clip and Hard Clip are mastering-style clippers; Fold is a modular-synth
  wavefolder.
- Algorithm: a static waveshaper with Bias before it and DC removal after it. Shapes: tanh;
  tanh above zero and e^x - 1 below; a cubic soft clipper; a hard clamp; a sine folder. Tape adds
  a +6 dB pre-emphasis above 4 kHz before the shaper and its exact inverse after it. Oversampling
  (Off, 2×, 4×, 8×) uses linear-phase polyphase halfband FIR stages (95, 23 and 15 taps, Kaiser
  window) with first-order antiderivative antialiasing (ADAA) on the shaper and a 3-tap
  correction of ADAA's high-frequency loss. Tone is a ±6 dB tilt around 1 kHz. Auto Gain matches
  the RMS of a -12 dBFS test sine.
- Latency: always 54 samples, the 8× chain rounded up; the other modes pad to it, so the latency
  never changes and Mix stays aligned.
- Default oversampling is 4× (spec 54 said 2×): with heavy drive 2× leaves aliases at -42 dB,
  4× reaches -71 to -75 dB like kHs Distortion. CPU, stereo at 48 kHz, 24 dB of drive, one core
  of a Ryzen 9 3900XT (`cargo test --release -p mini-saturation -- --ignored cpu --nocapture`):
  Off 0.9 %, 2× 1.5 %, 4× 2.9 %, 8× 5.6 % (the halfbands run in f32 over contiguous windows with
  eight running sums, and ADAA keeps the last antiderivative; before that, 4× took 9.7 %).
- Measured against (tests in `plugins/mini-saturation/src/dsp.rs`):

| Target | Published value | mini saturation |
|---|---|---|
| Symmetry and harmonics | A symmetric curve makes only odd harmonics; asymmetry (tube, bias) adds even ones | Tape, Soft and Hard: even harmonics below -70 dB; Tube and biased Tape: 2nd harmonic above -30 dB; no DC left |
| Aliasing | Harmonics above Nyquist fold back unless oversampled | hard-clipped 5 kHz sine at 36 dB: worst alias -14 dB Off, -48 dB at 4×, -71 dB at 8× |
| Auto Gain | Drive changes the color more than the loudness | every shape within 0.5 dB of the input RMS from 0 to 36 dB of drive |
| Clean to dirty | A quiet signal through little drive stays clean | -40 dBFS at 0 dB drive: harmonics below -70 dB |
| Fixed latency | Reported once, the same in every mode | the impulse lands on the reported 54 samples in all four modes |
| Tone | A tilt around 1 kHz | ±100 %: more than 5 dB up at one end and down at the other; 0 % flat |
| Against kHs Distortion: shapes | 200 Hz sine at 0 dBFS, 12 dB drive, in miniplay's host | Tape = Overdrive (H3/H5/H7 -11.6/-19.5/-26.9 against -11.3/-18.9/-25.8 dB); Hard = Hard Clip and Fold = Sine within 0.2 dB. Soft Clip is a cubic clipper, unlike kHs Saturate; Tube has no kHs match |
| Against kHs Distortion: aliasing | 5 kHz sine at +20 dB: kHs -74 dB (Hard Clip), -78 dB (Overdrive) | 4×: -71 / -75 dB; the default 2×: -49 / -42 dB; 8×: -86 / -106 dB |

### mini chorus

- References by Mode: Chorus is the bucket-brigade (BBD) chorus of 1980s polysynths and the
  classic stereo chorus pedal (1 to 4 voices, a soft high cut); Flanger is a "jet" flanger with a
  short delay and strong positive or negative feedback; Vibrato is a pitch-vibrato pedal (its
  preset runs 100 % wet).
- Algorithm: cubic-interpolated delay lines, one LFO per voice spread evenly in phase, the R
  channel offset by Stereo Phase. Each voice sweeps between Delay and Delay · (1 - 0.95 · Depth).
  Spread detunes the voices' center delays and pans them. Feedback (up to ±95 %) comes from
  voice 1, read before the write so the loop is exactly its delay. High Cut is 12 dB/oct on the
  wet signal and 6 dB/oct in the loop. Random is a smooth random LFO.
- Measured against (tests in `plugins/mini-chorus/src/dsp.rs`):

| Target | Published value | mini chorus |
|---|---|---|
| Vibrato depth | Pitch follows the slope of the delay: peak deviation = sweep · 2π · rate | measured deviation within 10 % of theory (4 ms, 40 %, 5 Hz) |
| Flanger comb | Peaks at k / delay, notches halfway; positive and negative feedback swap them | measured sines within 1 dB of the drawn comb at ±70 % and 0 % feedback; notches deeper than 30 dB |
| Wide but mono-compatible | Decorrelated sides that do not cancel in mono | 4 voices, 100 % Spread: L/R correlation under 0.9, mono sum loses less than 3 dB |
| No zipper noise | Delay moves glide | block-wise jumps between 2 and 20 ms never bend a 220 Hz sine more than 0.002 |
| Synced LFO, bounded feedback | The sweep follows the tempo; full feedback rings out | 1/4 at 120 BPM sweeps every 0.5 s; ±100 % feedback dies away |
| Against kHs Chorus | Click train in miniplay's host: kHs sweeps Delay to Delay + Depth, one tap per side in antiphase | set alike (1 voice, 180°, 8 ms, 4 ms swing) the taps trace the same 4.02–8.02 ms path at 0.6 Hz; tap level 0.47 against 0.43 |
| Against kHs Chorus and Flanger: Mix | kHs Mix 100 % keeps the dry signal (equal blend, the deepest comb) | mini Mix 50 % is that blend; 100 % is wet only, which Vibrato needs. Feedback combs match in shape: peaks and notches swap with the sign |

## Notes

Dependency licenses, checked before use:

| Component | License |
|---|---|
| baseview 0.4 | MIT OR Apache-2.0 |
| egui-baseview 0.9 | MIT OR Apache-2.0 |
| egui 0.37 | MIT OR Apache-2.0 |
| vst3 0.3 (bindings) | MIT OR Apache-2.0 |
| clap-sys 0.6 | MIT OR Apache-2.0 |
| rtrb, png, windows-sys | MIT OR Apache-2.0 |
| raw-window-handle | MIT OR Apache-2.0 OR Zlib |
| Inter font subsets (`crates/mini-ui/assets/fonts`) | SIL OFL 1.1 (`OFL.txt`) |

VST is a registered trademark of Steinberg Media Technologies GmbH.
