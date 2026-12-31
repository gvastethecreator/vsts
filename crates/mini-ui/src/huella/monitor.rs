//! Isolated cue output. This module has no pointer to the host's audio buffers.
//! Only an explicit press of Play opens the Windows default audio device.
use mini_core::{Dsp, Engine, Shared};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows_sys::Win32::Media::Audio::*;

/// Processed samples and their optional gain reduction, both trimmed by the engine delay.
struct Render {
    samples: Vec<[f32; 2]>,
    reduction: Vec<f32>,
}

#[derive(Default)]
pub(super) struct Monitor {
    pub position: Arc<AtomicUsize>,
    cancelled: Arc<AtomicBool>,
    job: Option<JoinHandle<bool>>,
    pub failed: bool,
    pub preview: Vec<[f32; 2]>,
    pub reduction: Vec<f32>,
    result: Option<std::sync::mpsc::Receiver<Render>>,
    listening: bool,
}

impl Monitor {
    pub fn playing(&self) -> bool {
        self.listening && self.job.is_some()
    }

    pub fn poll(&mut self) {
        if let Some(samples) = self.result.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.preview = samples.samples;
            self.reduction = samples.reduction;
            self.result = None;
        }
        if self.job.as_ref().is_some_and(|t| t.is_finished()) {
            self.failed = !self.job.take().unwrap().join().unwrap_or(false);
        }
    }

    pub fn stop(&mut self) {
        self.result = None;
        // The paused selection keeps its last render until a replacement is ready.
        self.cancelled.store(true, Ordering::Release);
        if let Some(t) = self.job.take() {
            let _ = t.join();
        }
        self.position.store(0, Ordering::Relaxed);
    }

    pub fn render<D: Dsp>(&mut self, source: &Shared, audio: Vec<[f32; 2]>, tempo: f32, delta: bool, listen: bool) {
        self.stop();
        self.failed = false;
        let (send, rx) = std::sync::mpsc::sync_channel(1);
        self.result = Some(rx);
        self.listening = listen;
        self.cancelled.store(false, Ordering::Release);
        let cancelled = self.cancelled.clone();
        let position = self.position.clone();
        let rate = source.sample_rate();
        let lag = source.telemetry.latency.load(Ordering::Relaxed);
        let values: Vec<_> = (0..source.defs.len()).map(|i| source.params.get(i)).collect();
        let solo = source.audition.load(Ordering::Relaxed);
        let defs = source.defs;
        self.job = thread::Builder::new()
            .name("mini-cue".into())
            .spawn(move || {
                let patch = Shared::new(defs);
                patch.set_sample_rate(rate);
                patch.audition.store(solo, Ordering::Relaxed);
                for (i, value) in values.into_iter().enumerate() {
                    patch.params.set(i, value);
                }
                let mut engine = Engine::<D>::new(&patch, rate, 512, lag);
                let mut left = [0.; 512];
                let mut right = [0.; 512];
                let mut preview = Vec::with_capacity(audio.len());
                let mut stereo = if listen { Vec::with_capacity(audio.len() * 2) } else { Vec::new() };
                let lag = lag as usize;
                let mut reduction = if engine.dsp.reduction_buffer().is_some() { Vec::with_capacity(audio.len()) } else { Vec::new() };
                for offset in (0..audio.len() + lag).step_by(512) {
                    if cancelled.load(Ordering::Acquire) {
                        return true;
                    }
                    let n = 512.min(audio.len() + lag - offset);
                    for i in 0..n {
                        [left[i], right[i]] = audio.get(offset + i).copied().unwrap_or_default();
                    }
                    engine.process(&patch, &mut left[..n], Some(&mut right[..n]), tempo);
                    let history = engine.dsp.reduction_buffer();
                    for i in 0..n {
                        if offset + i < lag {
                            continue;
                        }
                        let j = offset + i - lag;
                        preview.push([left[i], right[i]]);
                        if let Some(db) = &history {
                            reduction.push(db[i]);
                        }
                        if !listen {
                            continue;
                        }
                        let fade = ((j.min(audio.len() - j)) as f32 / (rate * 0.004)).min(1.);
                        for (dry, wet) in audio[j].into_iter().zip([left[i], right[i]]) {
                            let sample = if delta { wet - dry } else { wet };
                            stereo.push((sample.clamp(-1., 1.) * fade * 32767.) as i16);
                        }
                    }
                }
                if send.send(Render { samples: preview, reduction }).is_err() || !listen || cancelled.load(Ordering::Acquire) {
                    return true;
                }
                output(&stereo, rate as u32, &cancelled, &position)
            })
            .ok();
        self.failed = self.job.is_none();
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop()
    }
}

fn output(pcm: &[i16], rate: u32, cancelled: &AtomicBool, position: &AtomicUsize) -> bool {
    let fmt = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 2,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * 4,
        nBlockAlign: 4,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let mut device = std::ptr::null_mut();
    let mut header = WAVEHDR {
        lpData: pcm.as_ptr().cast_mut().cast(),
        dwBufferLength: std::mem::size_of_val(pcm) as u32,
        ..Default::default()
    };
    let size = std::mem::size_of::<WAVEHDR>() as u32;
    // The header and samples stay alive on this thread until the driver
    // returns the buffer. No system callback can outlive the plug-in module.
    unsafe {
        if waveOutOpen(&mut device, WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL) != 0 {
            return false;
        }
        let mut ok = waveOutPrepareHeader(device, &mut header, size) == 0;
        if ok {
            ok = waveOutWrite(device, &mut header, size) == 0;
            let begin = std::time::Instant::now();
            while waveOutUnprepareHeader(device, &mut header, size) == WAVERR_STILLPLAYING {
                if cancelled.load(Ordering::Acquire) || begin.elapsed().as_secs() > 7 {
                    waveOutReset(device);
                }
                position.store((rate as f32 * begin.elapsed().as_secs_f32()) as usize, Ordering::Relaxed);
                thread::sleep(Duration::from_millis(8));
            }
        }
        waveOutClose(device);
        ok
    }
}
