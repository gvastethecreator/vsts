//! mini compressor: a clean feed-forward compressor that covers VCA bus "glue" and fast FET-style
//! punch, with its transfer curve, a level history and a gain-reduction meter.

mod dsp;

use std::collections::VecDeque;

use mini_plug::egui::{pos2, vec2, Align2, CornerRadius, CursorIcon, Rect, Sense, Shape, Stroke};
use mini_plug::mini_ui::kit::{bold, font};
use mini_plug::mini_ui::{plot, theme};
use mini_plug::{egui, Control, Group, Info, Kit, ParamDef, Plugin, Preset, Unit};

pub use dsp::{curve, Compressor};

pub mod param {
    pub const THRESHOLD: usize = 0;
    pub const RATIO: usize = 1;
    pub const KNEE: usize = 2;
    pub const ATTACK: usize = 3;
    pub const RELEASE: usize = 4;
    pub const AUTO_RELEASE: usize = 5;
    pub const MAKEUP: usize = 6;
    pub const AUTO_MAKEUP: usize = 7;
    pub const DETECTION: usize = 8;
    pub const LOOKAHEAD: usize = 9;
    pub const SC_HIGH_PASS: usize = 10;
    pub const STEREO_LINK: usize = 11;
    pub const MIX: usize = 12;
    pub const OUTPUT: usize = 13;
}

pub static PARAMS: [ParamDef; 15] = [
    ParamDef::linear("threshold", "Threshold", -60.0, 0.0, -18.0, Unit::Db),
    ParamDef::log("ratio", "Ratio", 1.0, 20.0, 4.0, Unit::Ratio),
    ParamDef::linear("knee", "Knee", 0.0, 24.0, 6.0, Unit::Db),
    ParamDef::log("attack", "Attack", 0.05, 200.0, 10.0, Unit::Ms),
    ParamDef::log("release", "Release", 5.0, 2000.0, 120.0, Unit::Ms),
    ParamDef::toggle("auto_release", "Auto Release", false).short("Auto"),
    ParamDef::linear("makeup", "Makeup", -12.0, 24.0, 0.0, Unit::Db),
    ParamDef::toggle("auto_makeup", "Auto Makeup", false).short("Auto"),
    ParamDef::choice("detection", "Detection", &["Peak", "RMS"], 0),
    ParamDef::linear("lookahead", "Lookahead", 0.0, 10.0, 0.0, Unit::Ms),
    ParamDef::log("sc_high_pass", "SC High-pass", 20.0, 500.0, 20.0, Unit::Hz).short("SC HPF"),
    ParamDef::linear("stereo_link", "Stereo Link", 0.0, 100.0, 100.0, Unit::Percent).short("Link"),
    ParamDef::linear("mix", "Mix", 0.0, 100.0, 100.0, Unit::Percent),
    ParamDef::linear("output", "Output", -24.0, 12.0, 0.0, Unit::Db).bipolar(),
    ParamDef::BYPASS,
];

static PRESETS: [Preset; 5] = [
    Preset { name: "Gentle glue", values: &[("threshold", -20.0), ("ratio", 2.0), ("knee", 12.0), ("attack", 30.0), ("auto_release", 1.0), ("auto_makeup", 1.0)] },
    Preset { name: "Vocal level", values: &[("threshold", -24.0), ("ratio", 4.0), ("knee", 6.0), ("attack", 5.0), ("release", 80.0), ("makeup", 6.0)] },
    Preset { name: "Drum punch", values: &[("threshold", -18.0), ("ratio", 6.0), ("knee", 3.0), ("attack", 25.0), ("release", 60.0), ("makeup", 4.0)] },
    Preset { name: "Limiter-ish", values: &[("threshold", -6.0), ("ratio", 20.0), ("knee", 0.0), ("attack", 0.1), ("release", 50.0), ("lookahead", 5.0)] },
    Preset { name: "Parallel smash", values: &[("threshold", -40.0), ("ratio", 10.0), ("knee", 0.0), ("attack", 1.0), ("release", 100.0), ("makeup", 12.0), ("mix", 35.0)] },
];

pub struct MiniCompressor;

/// Frames of level history (about 4 s at 60 fps).
const HISTORY: usize = 240;
const FLOOR_DB: f32 = -60.0;

#[derive(Default)]
pub struct View {
    /// (input dB, output dB, reduction dB) per frame.
    history: VecDeque<(f32, f32, f32)>,
    level_db: f32,
    reduction: f32,
}

impl Plugin for MiniCompressor {
    const INFO: Info = Info {
        name: c"mini compressor",
        clap_id: c"dev.gvaste.mini.compressor",
        vst3_id: *b"GvasteMiniComp01",
        description: c"Clean feed-forward compressor for glue and punch",
        clap_features: &[c"audio-effect", c"compressor", c"stereo"],
        vst3_category: "Fx|Dynamics",
        short_name: "compressor",
        accent: (0xf2685a, 0xc9402f),
    };
    const PARAMS: &'static [ParamDef] = &PARAMS;
    const PRESETS: &'static [Preset] = &PRESETS;
    const CARD: &'static [&'static str] = &["threshold", "ratio", "attack", "release", "makeup", "mix"];
    type Dsp = Compressor;
    type View = View;

    fn latency(params: &[f32], rate: f32) -> u32 {
        dsp::lookahead_samples(params, rate) as u32
    }

    fn editor(view: &mut View, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let groups = [
            Group { title: "Curva", controls: &[Control::Knob(THRESHOLD), Control::Knob(RATIO), Control::Knob(KNEE)], toggles: &[] },
            Group { title: "Tiempos", controls: &[Control::Knob(ATTACK), Control::Knob(RELEASE)], toggles: &[(AUTO_RELEASE, "Auto")] },
            Group { title: "Ganancia", controls: &[Control::Knob(MAKEUP)], toggles: &[(AUTO_MAKEUP, "Auto")] },
            Group { title: "Detector", controls: &[Control::Steps(DETECTION), Control::Knob(LOOKAHEAD), Control::Knob(SC_HIGH_PASS), Control::Knob(STEREO_LINK)], toggles: &[] },
        ];
        let layout = kit.layout(ui, &groups);
        let p = ui.painter().clone();
        kit.pal.screen(&p, layout.view);
        read_meters(view, kit);
        let inner = layout.view.shrink2(vec2(12.0, 10.0));
        let side = inner.height().min(inner.width() * 0.42);
        let transfer = Rect::from_min_size(inner.min, vec2(side, inner.height()));
        let meter = Rect::from_min_max(pos2(inner.right() - 40.0, inner.top()), inner.max);
        let history = Rect::from_min_max(pos2(transfer.right() + 16.0, inner.top()), pos2(meter.left() - 14.0, inner.bottom()));
        transfer_view(view, kit, ui, transfer);
        history_view(view, kit, &p, history);
        reduction_meter(view, kit, &p, meter);
        kit.side(ui, layout.side, MIX, OUTPUT);
        kit.groups(ui, layout.groups, &groups);
    }
}

fn to_db(x: f32) -> f32 {
    if x > 1e-6 { 20.0 * x.log10() } else { -120.0 }
}

/// Takes the audio thread's "since the last frame" values and adds a history entry.
fn read_meters(view: &mut View, kit: &Kit) {
    let m = &kit.shared.telemetry.meters;
    let (reduction, level, out) = (m[0].get(), m[1].get(), m[2].get());
    for meter in &m[..3] {
        meter.set(0.0);
    }
    view.level_db = to_db(level);
    // The meter falls back slowly, like a needle.
    view.reduction = if reduction > view.reduction { reduction } else { (view.reduction - 0.6).max(reduction) };
    view.history.push_back((view.level_db, to_db(out), reduction));
    while view.history.len() > HISTORY {
        view.history.pop_front();
    }
}

/// Input dB across, output dB up: the knee shaded, the threshold dashed, the level as a dot.
/// Drag across to move Threshold; the wheel changes Ratio.
fn transfer_view(view: &View, kit: &Kit, ui: &mut egui::Ui, rect: Rect) {
    use param::*;
    let pal = kit.pal;
    let p = ui.painter_at(rect.expand(6.0));
    let plot = Rect::from_min_max(rect.min + vec2(22.0, 2.0), rect.max - vec2(0.0, 14.0));
    let x = |db: f32| plot.left() + plot.width() * ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0);
    let y = |db: f32| plot::db_y(plot, db, 0.0, FLOOR_DB);
    for db in [-12.0, -24.0, -36.0, -48.0] {
        p.line_segment([pos2(x(db), plot.top()), pos2(x(db), plot.bottom())], Stroke::new(1.0_f32, pal.line));
        p.line_segment([pos2(plot.left(), y(db)), pos2(plot.right(), y(db))], Stroke::new(1.0_f32, pal.line));
        p.text(pos2(plot.left() - 4.0, y(db)), Align2::RIGHT_CENTER, format!("{db:.0}"), font(9.5), pal.faint);
        p.text(pos2(x(db), plot.bottom() + 2.0), Align2::CENTER_TOP, format!("{db:.0}"), font(9.5), pal.faint);
    }
    p.add(Shape::dashed_line(&[pos2(x(FLOOR_DB), y(FLOOR_DB)), pos2(x(0.0), y(0.0))], Stroke::new(1.0_f32, pal.line2), 3.0, 3.0));

    let (threshold, ratio, knee) = (kit.plain(THRESHOLD), kit.plain(RATIO), kit.plain(KNEE));
    let values: Vec<f32> = (0..PARAMS.len()).map(|i| kit.plain(i)).collect();
    let makeup = dsp::makeup_db(&values);
    if knee > 0.0 {
        let band = Rect::from_min_max(pos2(x(threshold - knee / 2.0), plot.top()), pos2(x(threshold + knee / 2.0), plot.bottom()));
        p.rect_filled(band, CornerRadius::ZERO, pal.accent_fill(0.08));
    }
    p.add(Shape::dashed_line(&[pos2(x(threshold), plot.top()), pos2(x(threshold), plot.bottom())], Stroke::new(1.0_f32, theme::alpha(pal.ink, 0.4)), 4.0, 3.0));
    let points: Vec<egui::Pos2> = (0..=120).map(|i| {
        let db = FLOOR_DB * (1.0 - i as f32 / 120.0);
        pos2(x(db), y(curve(db, threshold, ratio, knee) + makeup))
    }).collect();
    plot::line(&p, points, 2.2, pal.accent);
    if view.level_db > FLOOR_DB {
        let at = pos2(x(view.level_db), y(curve(view.level_db, threshold, ratio, knee) + makeup));
        p.circle_filled(at, 7.0, theme::alpha(pal.accent, 0.25));
        p.circle_filled(at, 4.0, pal.ink);
    }
    let label = format!("{} · {}", PARAMS[THRESHOLD].text(kit.shared.params.get(THRESHOLD)), PARAMS[RATIO].text(kit.shared.params.get(RATIO)));
    p.text(pos2(plot.left() + 6.0, plot.top() + 4.0), Align2::LEFT_TOP, label, bold(11.0), pal.accent);

    let r = ui.interact(plot, ui.scope_id().with("transfer"), Sense::click_and_drag());
    kit.drag_xy(ui, &r, Some(THRESHOLD), None, |pos| (((pos.x - plot.left()) / plot.width()), 0.0));
    kit.wheel(ui, &r, RATIO);
    if r.hovered() || r.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
}

/// Input level in gray, output in the accent color, gain reduction hanging from the top.
fn history_view(view: &View, kit: &Kit, p: &egui::Painter, rect: Rect) {
    let pal = kit.pal;
    let plot = Rect::from_min_max(rect.min + vec2(0.0, 2.0), rect.max - vec2(0.0, 14.0));
    let y = |db: f32| plot::db_y(plot, db, 0.0, FLOOR_DB);
    for db in [-12.0, -24.0, -36.0, -48.0] {
        p.line_segment([pos2(plot.left(), y(db)), pos2(plot.right(), y(db))], Stroke::new(1.0_f32, pal.line));
    }
    let n = view.history.len();
    let x = |i: usize| plot.right() - plot.width() * (n - 1 - i) as f32 / (HISTORY - 1) as f32;
    let input: Vec<egui::Pos2> = view.history.iter().enumerate().map(|(i, h)| pos2(x(i), y(h.0))).collect();
    plot::fill_under(p, &input, plot.bottom(), theme::alpha(pal.ink, 0.10));
    let output: Vec<egui::Pos2> = view.history.iter().enumerate().map(|(i, h)| pos2(x(i), y(h.1))).collect();
    plot::line(p, output, 1.6, pal.accent);
    let reduction: Vec<egui::Pos2> = view.history.iter().enumerate().map(|(i, h)| pos2(x(i), plot.top() + plot.height() * (h.2 / -FLOOR_DB).min(1.0))).collect();
    if reduction.len() >= 2 {
        let mut mesh = egui::epaint::Mesh::default();
        let fill = pal.accent_fill(0.35);
        for q in &reduction {
            mesh.colored_vertex(pos2(q.x, plot.top()), fill);
            mesh.colored_vertex(*q, fill);
        }
        for i in 0..reduction.len() as u32 - 1 {
            mesh.add_triangle(i * 2, i * 2 + 1, i * 2 + 2);
            mesh.add_triangle(i * 2 + 1, i * 2 + 3, i * 2 + 2);
        }
        p.add(Shape::mesh(mesh));
    }
    p.text(pos2(plot.left(), plot.bottom() + 2.0), Align2::LEFT_TOP, "4 s", font(9.5), pal.faint);
    p.text(pos2(plot.right(), plot.bottom() + 2.0), Align2::RIGHT_TOP, "ahora", font(9.5), pal.faint);
}

/// The gain-reduction bar: 0 at the top, 24 dB at the bottom, with its value.
fn reduction_meter(view: &View, kit: &Kit, p: &egui::Painter, rect: Rect) {
    let pal = kit.pal;
    let bar = Rect::from_min_max(pos2(rect.center().x - 6.0, rect.top() + 18.0), pos2(rect.center().x + 6.0, rect.bottom() - 16.0));
    p.text(pos2(rect.center().x, rect.top()), Align2::CENTER_TOP, "GR", bold(10.0), pal.faint);
    p.rect_filled(bar, CornerRadius::same(3), pal.well);
    let depth = (view.reduction / 24.0).clamp(0.0, 1.0);
    if depth > 0.0 {
        p.rect_filled(Rect::from_min_max(bar.min, pos2(bar.right(), bar.top() + bar.height() * depth)), CornerRadius::same(3), pal.accent);
    }
    for db in [6.0, 12.0, 18.0] {
        let ty = bar.top() + bar.height() * db / 24.0;
        p.line_segment([pos2(bar.left() - 4.0, ty), pos2(bar.left() - 1.0, ty)], Stroke::new(1.0_f32, pal.faint));
    }
    p.text(pos2(rect.center().x, rect.bottom()), Align2::CENTER_BOTTOM, format!("{:.1}", -view.reduction), bold(10.5), pal.ink);
}

mini_plug::export!(MiniCompressor);
