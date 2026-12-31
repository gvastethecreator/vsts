//! A development window for a plugin's editor, fed by a test signal on a fake audio thread.
//!
//! `cargo run -p mini-<effect> --example preview-<effect> -- [--light] [--shot <file.png>] [key=value ...]`
//! `--shot` renders the editor headless to a PNG after the views fill up, then exits. `key=value` sets
//! plain parameter values, as in the saved state.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use mini_core::{Engine, Shared};

use crate::{editor_frame, Plugin};

/// A plucked tone every half second and a noise snap on the off-beats: something for every view.
struct TestSignal {
    n: u64,
    rate: f32,
    noise: u32,
}

impl TestSignal {
    fn next(&mut self) -> (f32, f32) {
        let t = (self.n % (self.rate as u64)) as f32 / self.rate;
        let beat = t % 0.5;
        let notes = [220.0, 277.18, 329.63, 440.0];
        let note = notes[((self.n / (self.rate as u64 / 2)) % 4) as usize];
        let tone = (std::f32::consts::TAU * note * beat).sin() * (-beat * 9.0).exp() * 0.35;
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        let white = self.noise as f32 / u32::MAX as f32 * 2.0 - 1.0;
        let snap_t = (t + 0.25) % 0.5;
        let snap = white * (-snap_t * 60.0).exp() * 0.25;
        self.n += 1;
        (tone + snap, tone * 0.9 + snap)
    }
}

pub fn run<P: Plugin>() {
    let mut args = std::env::args().skip(1);
    let shared = Arc::new(Shared::new(P::PARAMS));
    let mut shot: Option<PathBuf> = None;
    let mut state = String::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--light" => shared.set_theme(mini_core::Theme::Light),
            "--dark" => shared.set_theme(mini_core::Theme::Dark),
            "--size" => {
                if let Some((w, h)) = args.next().and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))) {
                    shared.set_editor_size((w, h));
                }
            }
            "--surface" => {
                let names = ["flat", "relief", "console", "layers"];
                if let Some(i) = args.next().and_then(|v| names.iter().position(|n| *n == v)) {
                    shared.set_surface(mini_core::Surface::ALL[i]);
                }
            }
            "--shot" => shot = args.next().map(PathBuf::from),
            kv if kv.contains('=') => state.push_str(&format!("{kv}\n")),
            other => eprintln!("ignored argument {other}"),
        }
    }
    shared.load_state(&state);

    let rate = 48000.0;
    shared.set_sample_rate(rate);
    let block = 480;
    let mut engine = Engine::<P::Dsp>::new(&shared, rate, block, crate::current_latency::<P>(&shared, rate));
    let mut signal = TestSignal { n: 0, rate, noise: 0x1234_5678 };
    let (mut left, mut right) = (vec![0.0; block], vec![0.0; block]);
    let mut feed = move |shared: &Shared, frames: usize| {
        for _ in 0..frames / block {
            for i in 0..block {
                (left[i], right[i]) = signal.next();
            }
            engine.process(shared, &mut left, Some(&mut right), 120.0);
        }
    };

    if let Some(path) = shot {
        // Headless: 2.5 s of simulated audio and 60 fps editor frames, then the last frame to PNG.
        shared.editor_open.store(true, Ordering::Relaxed);
        let mut frame = editor_frame::<P>(shared.clone(), Box::new(()));
        let fps = 60;
        let size = crate::mini_ui::constrain(shared.editor_size(crate::mini_ui::DEFAULT_SIZE));
        let (w, h, pixels) = crate::mini_ui::raster::render(size, 1.5, fps * 5 / 2, 1.0 / fps as f64, &mut |ctx| { frame(ctx); }, &mut || feed(&shared, rate as usize / fps));
        let write = || -> Result<(), String> {
            let file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
            let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header().and_then(|mut wr| wr.write_image_data(&pixels)).map_err(|e| e.to_string())
        };
        match write() {
            Ok(()) => println!("{}", path.display()),
            Err(e) => eprintln!("screenshot failed: {e}"),
        }
        return;
    }

    let running = Arc::new(AtomicBool::new(true));
    let audio = {
        let (shared, running) = (shared.clone(), running.clone());
        thread::spawn(move || {
            while running.load(Ordering::Relaxed) {
                feed(&shared, block);
                thread::sleep(Duration::from_millis(10));
            }
        })
    };
    let title = format!("{} preview", P::INFO.name_str());
    crate::mini_ui::run_blocking(&title, shared.clone(), editor_frame::<P>(shared, Box::new(())));
    running.store(false, Ordering::Relaxed);
    let _ = audio.join();
}
