//! mini EQ: six analog-matched parametric bands over a live spectrum, with Scale as one macro
//! for the whole curve.

mod dsp;

use mini_plug::egui::{pos2, vec2, Align2, CornerRadius, CursorIcon, Pos2, Rect, Sense, Stroke};
use mini_plug::mini_ui::kit::{bold, font};
use mini_plug::mini_ui::spectrum::Analyzer;
use mini_plug::mini_ui::{plot, theme};
use mini_plug::{egui, Control, Group, Info, Kit, ParamDef, Plugin, Preset, Unit};

pub use dsp::{analog_db, design, Band, BandType, Biquad, Eq, BANDS};

pub mod param {
    /// Field offsets inside a band; band `b` (0-based) starts at `b * 6`.
    pub const ON: usize = 0;
    pub const TYPE: usize = 1;
    pub const FREQ: usize = 2;
    pub const GAIN: usize = 3;
    pub const Q: usize = 4;
    pub const SLOPE: usize = 5;
    pub const SCALE: usize = 36;
    pub const MIX: usize = 37;
    pub const OUTPUT: usize = 38;
}

const TYPES: &[&str] = &["Low Cut", "Low Shelf", "Bell", "Notch", "High Shelf", "High Cut"];
const TYPE_LABELS: &[&str] = &["LC", "LS", "Bell", "Notch", "HS", "HC"];
const SLOPES: &[&str] = &["12 dB/oct", "24 dB/oct", "48 dB/oct"];
const SLOPE_LABELS: &[&str] = &["12", "24", "48"];

macro_rules! band {
    ($n:literal, $kind:expr, $freq:expr, $q:expr, $on:expr) => {
        [
            ParamDef::toggle(concat!("b", $n, "_on"), concat!("Band ", $n, " On"), $on).short("On"),
            ParamDef::choice(concat!("b", $n, "_type"), concat!("Band ", $n, " Type"), TYPES, $kind).labels(TYPE_LABELS).short("Type"),
            ParamDef::log(concat!("b", $n, "_freq"), concat!("Band ", $n, " Freq"), 20.0, 20000.0, $freq, Unit::Hz).short("Freq"),
            ParamDef::linear(concat!("b", $n, "_gain"), concat!("Band ", $n, " Gain"), -24.0, 24.0, 0.0, Unit::Db).short("Gain").bipolar(),
            ParamDef::log(concat!("b", $n, "_q"), concat!("Band ", $n, " Q"), 0.1, 18.0, $q, Unit::None).short("Q"),
            ParamDef::choice(concat!("b", $n, "_slope"), concat!("Band ", $n, " Slope"), SLOPES, 1).labels(SLOPE_LABELS).short("Slope"),
        ]
    };
}

const BAND_DEFS: [[ParamDef; 6]; BANDS] = [
    band!(1, 0, 30.0, 0.71, false),
    band!(2, 1, 100.0, 0.71, true),
    band!(3, 2, 400.0, 1.0, true),
    band!(4, 2, 2500.0, 1.0, true),
    band!(5, 4, 8000.0, 0.71, true),
    band!(6, 5, 18000.0, 0.71, false),
];

pub static PARAMS: [ParamDef; 40] = {
    let mut out = [ParamDef::BYPASS; 40];
    let mut i = 0;
    while i < 36 {
        out[i] = BAND_DEFS[i / 6][i % 6];
        i += 1;
    }
    out[param::SCALE] = ParamDef::linear("scale", "Scale", 0.0, 200.0, 100.0, Unit::Percent);
    out[param::MIX] = ParamDef::linear("mix", "Mix", 0.0, 100.0, 100.0, Unit::Percent);
    out[param::OUTPUT] = ParamDef::linear("output", "Output", -24.0, 12.0, 0.0, Unit::Db).bipolar();
    out
};

static PRESETS: [Preset; 5] = [
    Preset { name: "Flat", values: &[] },
    Preset { name: "Warmth", values: &[("b2_gain", 2.5), ("b2_freq", 120.0), ("b5_gain", -1.5), ("b5_freq", 10000.0)] },
    Preset { name: "Air & presence", values: &[("b4_gain", 2.0), ("b4_freq", 3000.0), ("b4_q", 0.8), ("b5_gain", 3.5), ("b5_freq", 12000.0), ("b1_on", 1.0), ("b1_freq", 35.0)] },
    Preset { name: "Mud cut", values: &[("b1_on", 1.0), ("b1_freq", 40.0), ("b3_gain", -4.0), ("b3_freq", 300.0), ("b3_q", 1.4)] },
    Preset { name: "Loudness smile", values: &[("b2_gain", 4.0), ("b2_freq", 80.0), ("b3_gain", -2.0), ("b3_freq", 1000.0), ("b3_q", 0.7), ("b4_gain", 0.0), ("b5_gain", 4.0), ("b5_freq", 10000.0)] },
];

const ANALYZER: [&str; 4] = ["Off", "Pre", "Post", "Ambos"];
const TOP_DB: f32 = 18.0;
const BOTTOM_DB: f32 = -18.0;
const HIT: f32 = 14.0;

pub struct MiniEq;

/// Editor state that is never saved or automated: the selected band, Solo and the analyzer.
pub struct View {
    selected: usize,
    solo: bool,
    analyzer: usize,
    dragging: Option<usize>,
    input: Analyzer,
    output: Analyzer,
}

impl Default for View {
    fn default() -> Self {
        Self { selected: 2, solo: false, analyzer: 2, dragging: None, input: Analyzer::default(), output: Analyzer::default() }
    }
}

impl Plugin for MiniEq {
    const INFO: Info = Info {
        name: c"mini EQ",
        clap_id: c"dev.gvaste.mini.eq",
        vst3_id: *b"GvasteMiniEq0001",
        description: c"Six-band analog-matched parametric EQ",
        clap_features: &[c"audio-effect", c"equalizer", c"stereo"],
        vst3_category: "Fx|EQ",
        short_name: "EQ",
        accent: (0x5fd16f, 0x228a36),
    };
    const PARAMS: &'static [ParamDef] = &PARAMS;
    const PRESETS: &'static [Preset] = &PRESETS;
    const CARD: &'static [&'static str] = &["b2_gain", "b3_gain", "b4_gain", "b5_gain", "scale", "output"];
    type Dsp = Eq;
    type View = View;

    fn editor(view: &mut View, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let b = view.selected * 6;
        let kind = BandType::from_plain(kit.plain(b + TYPE));
        let mut band_controls = vec![Control::Steps(b + TYPE), Control::Knob(b + FREQ)];
        if kind.has_gain() {
            band_controls.push(Control::Knob(b + GAIN));
        }
        band_controls.push(Control::Knob(b + Q));
        if kind.is_cut() {
            band_controls.push(Control::Steps(b + SLOPE));
        }
        band_controls.push(Control::Slot(64.0));
        let title = format!("Banda {}", view.selected + 1);
        let groups = [
            Group { title: "Bandas", controls: &[Control::Slot(186.0)], toggles: &[] },
            Group { title: "Analizador", controls: &[Control::Slot(Kit::segments_width(&ANALYZER))], toggles: &[] },
            Group { title: &title, controls: &band_controls, toggles: &[(b + ON, "On")] },
            Group { title: "Global", controls: &[Control::Knob(SCALE)], toggles: &[] },
        ];
        let layout = kit.layout(ui, &groups);
        kit.pal.screen(ui.painter(), layout.view);
        curve_view(view, kit, ui, layout.view.shrink2(vec2(12.0, 10.0)));
        kit.side(ui, layout.side, MIX, OUTPUT);
        let slots = kit.groups(ui, layout.groups, &groups);
        band_chips(view, kit, ui, slots[0]);
        let mid = |r: Rect| Rect::from_min_size(pos2(r.left(), r.center().y - 12.0), vec2(r.width(), 24.0));
        if let Some(i) = kit.segments(ui, mid(slots[1]), ui.scope_id().with("analyzer"), &ANALYZER, view.analyzer) {
            view.analyzer = i;
        }
        solo_key(view, kit, ui, mid(slots[2]));
        kit.shared.audition.store(if view.solo { view.selected as u32 + 1 } else { 0 }, std::sync::atomic::Ordering::Relaxed);
    }
}

fn values(kit: &Kit) -> Vec<f32> {
    (0..PARAMS.len()).map(|i| kit.plain(i)).collect()
}

/// Six chips in two rows: the LED turns the band on, the label selects it.
fn band_chips(view: &mut View, kit: &Kit, ui: &mut egui::Ui, rect: Rect) {
    let pal = kit.pal;
    let p = ui.painter().clone();
    let (w, h) = ((rect.width() - 8.0) / 3.0, 26.0);
    let top = rect.center().y - h - 3.0;
    for band in 0..BANDS {
        let cell = Rect::from_min_size(pos2(rect.left() + (band % 3) as f32 * (w + 4.0), top + (band / 3) as f32 * (h + 6.0)), vec2(w, h));
        let on_index = band * 6 + param::ON;
        let on = kit.on(on_index);
        let selected = view.selected == band;
        let led = Rect::from_min_size(cell.min, vec2(20.0, h));
        let label = Rect::from_min_max(pos2(led.right(), cell.top()), cell.max);
        let rl = ui.interact(led, ui.scope_id().with(("band-on", band)), Sense::click()).on_hover_text(PARAMS[on_index].name);
        let rs = ui.interact(label, ui.scope_id().with(("band-sel", band)), Sense::click());
        if rl.clicked() {
            kit.set(on_index, if on { 0.0 } else { 1.0 });
        }
        if rs.clicked() {
            view.selected = band;
        }
        pal.key(&p, cell, rl.hovered() || rs.hovered());
        if selected {
            p.rect_stroke(cell, CornerRadius::same(5), Stroke::new(1.5_f32, pal.accent), egui::StrokeKind::Inside);
        }
        p.circle_filled(led.center() + vec2(2.0, 0.0), 3.5, if on { pal.accent } else { pal.faint });
        let kind = BandType::from_plain(kit.plain(band * 6 + param::TYPE)) as usize;
        p.text(label.left_center() + vec2(2.0, 0.0), Align2::LEFT_CENTER, format!("{} {}", band + 1, TYPE_LABELS[kind]), bold(11.0), if on { pal.ink } else { pal.mute });
    }
}

/// Solo: listen to the selected band only. Editor state, never saved or automated.
fn solo_key(view: &mut View, kit: &Kit, ui: &mut egui::Ui, rect: Rect) {
    let pal = kit.pal;
    let rect = Rect::from_min_size(rect.min, vec2(rect.width().min(58.0), rect.height()));
    let r = ui.interact(rect, ui.scope_id().with("solo"), Sense::click()).on_hover_text("Escuchar solo esta banda (no se automatiza ni se guarda)");
    if r.clicked() {
        view.solo = !view.solo;
    }
    let p = ui.painter();
    pal.key(p, rect, r.hovered());
    p.circle_filled(pos2(rect.left() + 11.0, rect.center().y), 3.5, if view.solo { pal.warn } else { pal.faint });
    p.text(pos2(rect.left() + 20.0, rect.center().y), Align2::LEFT_CENTER, "Solo", font(11.5), if view.solo { pal.ink } else { pal.mute });
}

/// The total curve over the live spectrum, the selected band's own curve, Solo's region, and six
/// numbered points: drag for frequency and gain, the wheel for Q, double-click for 0 dB.
fn curve_view(view: &mut View, kit: &Kit, ui: &mut egui::Ui, rect: Rect) {
    use param::*;
    let pal = kit.pal;
    let rate = kit.shared.sample_rate();
    let p = ui.painter_at(rect.expand(6.0));
    let plot = Rect::from_min_max(rect.min + vec2(24.0, 2.0), rect.max - vec2(0.0, 14.0));
    let y = |db: f32| plot::db_y(plot, db, TOP_DB, BOTTOM_DB);

    plot::freq_grid(&p, plot, &[12.0, 6.0, 0.0, -6.0, -12.0], TOP_DB, BOTTOM_DB, pal.line);
    p.line_segment([pos2(plot.left(), y(0.0)), pos2(plot.right(), y(0.0))], Stroke::new(1.0_f32, pal.line2));
    for db in [12.0, 6.0, 0.0, -6.0, -12.0] {
        p.text(pos2(plot.left() - 4.0, y(db)), Align2::RIGHT_CENTER, format!("{db:.0}"), font(9.5), pal.faint);
    }
    for (f, label) in [(100.0, "100"), (1000.0, "1k"), (10000.0, "10k")] {
        p.text(pos2(plot::freq_x(plot, f), plot.bottom() + 2.0), Align2::CENTER_TOP, label, font(9.5), pal.faint);
    }

    let t = &kit.shared.telemetry;
    if view.analyzer == 1 || view.analyzer == 3 {
        view.input.update(&t.input, rate);
        view.input.draw(&p, plot, rate, -10.0, -100.0, theme::alpha(pal.ink, 0.08));
    }
    if view.analyzer >= 2 {
        view.output.update(&t.output, rate);
        view.output.draw(&p, plot, rate, -10.0, -100.0, pal.accent_fill(0.16));
    }

    let v = values(kit);
    let bands: Vec<Band> = (0..BANDS).map(|i| Band::from_params(&v, i)).collect();
    let coefs: Vec<(usize, [Biquad; 4])> = bands.iter().map(|b| {
        let mut c = [Biquad::default(); 4];
        (design(b, rate, &mut c), c)
    }).collect();
    let band_db = |i: usize, f: f32| -> f32 { coefs[i].1[..coefs[i].0].iter().map(|s| s.db(f, rate)).sum() };
    let xs: Vec<f32> = (0..=((plot.width() / 2.0) as usize)).map(|i| plot.left() + i as f32 * 2.0).collect();
    let curve = |db: &dyn Fn(f32) -> f32| -> Vec<Pos2> { xs.iter().map(|&x| pos2(x, y(db(plot::x_freq(plot, x))))).collect() };

    let sel = view.selected;
    if view.solo {
        let solo = dsp::solo_design(&bands[sel], rate);
        let points = curve(&|f| solo.db(f, rate));
        plot::line(&p, points, 1.4, theme::alpha(pal.warn, 0.9));
    }
    if bands[sel].on {
        let points = curve(&|f| band_db(sel, f));
        plot::fill_under(&p, &points, y(0.0), pal.accent_fill(0.14));
        plot::line(&p, points, 1.0, theme::alpha(pal.accent, 0.5));
    }
    let total = curve(&|f| (0..BANDS).filter(|&i| bands[i].on).map(|i| band_db(i, f)).sum());
    plot::line(&p, total, 2.4, pal.accent);

    let point = |i: usize| -> Pos2 {
        let b = &bands[i];
        let gy = if b.kind.has_gain() { y(b.gain) } else { y(0.0) };
        pos2(plot::freq_x(plot, b.freq), gy.clamp(plot.top(), plot.bottom()))
    };
    let r = ui.interact(plot.expand(8.0), ui.scope_id().with("eq-view"), Sense::click_and_drag());
    let near = |pos: Pos2| -> Option<usize> {
        (0..BANDS).map(|i| (i, point(i).distance(pos))).filter(|&(_, d)| d < HIT).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
    };
    let hovered = r.hover_pos().and_then(near);
    if r.drag_started() {
        view.dragging = ui.input(|i| i.pointer.press_origin()).and_then(near);
        if let Some(i) = view.dragging {
            view.selected = i;
        }
    }
    if r.clicked() {
        if let Some(i) = r.interact_pointer_pos().and_then(near) {
            view.selected = i;
        }
    }
    if r.double_clicked() {
        if let Some(i) = r.interact_pointer_pos().and_then(near) {
            if bands[i].kind.has_gain() {
                kit.set(i * 6 + GAIN, PARAMS[i * 6 + GAIN].to_normalized(0.0));
            }
        }
    }
    if let Some(i) = view.dragging {
        let scale = (v[SCALE] / 100.0).max(0.01);
        let gain = bands[i].kind.has_gain().then_some(i * 6 + GAIN);
        kit.drag_xy(ui, &r, Some(i * 6 + FREQ), gain, |pos| {
            let freq = PARAMS[i * 6 + FREQ].to_normalized(plot::x_freq(plot, pos.x.clamp(plot.left(), plot.right())));
            let db = (TOP_DB - (pos.y - plot.top()) / plot.height() * (TOP_DB - BOTTOM_DB)) / scale;
            (freq, PARAMS[i * 6 + GAIN].to_normalized(db))
        });
        if r.drag_stopped() {
            view.dragging = None;
        }
    }
    if let Some(i) = hovered {
        kit.wheel(ui, &r, i * 6 + Q);
        ui.ctx().set_cursor_icon(if bands[i].kind.has_gain() { CursorIcon::Move } else { CursorIcon::ResizeHorizontal });
    }

    for i in 0..BANDS {
        let at = point(i);
        let (on, selected) = (bands[i].on, i == view.selected);
        if selected {
            p.circle_filled(at, 12.0, theme::alpha(pal.accent, 0.22));
        }
        p.circle_filled(at, 8.0, if on { if selected { pal.accent } else { theme::alpha(pal.accent, 0.85) } } else { theme::alpha(pal.faint, 0.7) });
        if selected {
            p.circle_stroke(at, 8.0, Stroke::new(1.5_f32, pal.ink));
        }
        let ink = if on { mini_plug::mini_ui::on_accent(pal.accent) } else { pal.ink };
        p.text(at, Align2::CENTER_CENTER, format!("{}", i + 1), bold(10.0), ink);
    }

    let b = &bands[sel];
    let base = sel * 6;
    let mut label = format!("Band {} · {} · {}", sel + 1, TYPES[b.kind as usize], PARAMS[base + FREQ].text(kit.shared.params.get(base + FREQ)));
    if b.kind.has_gain() {
        label += &format!(" · {}", PARAMS[base + GAIN].text(kit.shared.params.get(base + GAIN)));
    }
    label += &format!(" · Q {:.2}", v[base + Q]);
    p.text(pos2(plot.left() + 6.0, plot.top() + 2.0), Align2::LEFT_TOP, label, bold(11.0), pal.accent);
}

mini_plug::export!(MiniEq);
