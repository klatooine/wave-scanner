//! Audio output (48 kHz mono in, resampled to the device rate) using cpal.
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;

pub const AUDIO_RATE: u32 = 48_000;

pub struct AudioOut {
    buf: Arc<Mutex<VecDeque<f32>>>,
    stereo: bool,
    max: usize,
    #[cfg(feature = "audio")]
    _stream: Option<cpal::Stream>,
}

// cpal::Stream is !Send on some backends; we only create/drop it on the worker thread.
unsafe impl Send for AudioOut {}

impl AudioOut {
    /// Mono 48 kHz, ~300 ms max latency (radio).
    pub fn new() -> anyhow::Result<Self> {
        Self::open(false, 300)
    }

    /// `stereo`: push interleaved L,R pairs. `max_ms`: queue length before old audio is dropped.
    pub fn open(stereo: bool, max_ms: u32) -> anyhow::Result<Self> {
        let buf = Arc::new(Mutex::new(VecDeque::<f32>::with_capacity(AUDIO_RATE as usize * 2)));
        let max = (AUDIO_RATE * max_ms / 1000) as usize * if stereo { 2 } else { 1 };
        #[cfg(feature = "audio")]
        {
            use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
            let host = cpal::default_host();
            let dev = host.default_output_device().ok_or_else(|| anyhow::anyhow!("no audio output device"))?;
            let cfg = dev.default_output_config()?;
            let rate = cfg.sample_rate() as f64;
            let channels = cfg.channels() as usize;
            let sc: cpal::StreamConfig = cfg.clone().into();
            let err = |e| crate::warn!("audio", "stream error: {e}");
            // linear-interpolating resampler from 48 kHz to the device rate; yields (L, R)
            let mk = |b: Arc<Mutex<VecDeque<f32>>>| {
                let step = AUDIO_RATE as f64 / rate;
                let mut frac = 0.0f64;
                let (mut cur, mut nxt) = ([0f32; 2], [0f32; 2]);
                move |out: &mut dyn FnMut(f32, f32)| {
                    frac += step;
                    while frac >= 1.0 {
                        frac -= 1.0;
                        cur = nxt;
                        let mut q = b.lock();
                        nxt = if stereo {
                            match (q.pop_front(), q.pop_front()) { (Some(l), Some(r)) => [l, r], _ => [nxt[0] * 0.98, nxt[1] * 0.98] }
                        } else {
                            match q.pop_front() { Some(v) => [v, v], None => [nxt[0] * 0.98, nxt[1] * 0.98] }
                        };
                    }
                    let f = frac as f32;
                    out(cur[0] + (nxt[0] - cur[0]) * f, cur[1] + (nxt[1] - cur[1]) * f);
                }
            };
            let stream = match cfg.sample_format() {
                cpal::SampleFormat::F32 => {
                    let mut next = mk(buf.clone());
                    dev.build_output_stream(sc.clone(), move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                        for frame in data.chunks_mut(channels) {
                            next(&mut |l, r| for (i, s) in frame.iter_mut().enumerate() { *s = match i { 0 => l, 1 => r, _ => (l + r) * 0.5 }; });
                        }
                    }, err, None)?
                }
                cpal::SampleFormat::I16 => {
                    let mut next = mk(buf.clone());
                    dev.build_output_stream(sc.clone(), move |data: &mut [i16], _: &cpal::OutputCallbackInfo| {
                        for frame in data.chunks_mut(channels) {
                            next(&mut |l, r| for (i, s) in frame.iter_mut().enumerate() {
                                let v = match i { 0 => l, 1 => r, _ => (l + r) * 0.5 };
                                *s = (v.clamp(-1.0, 1.0) * 32767.0) as i16;
                            });
                        }
                    }, err, None)?
                }
                f => anyhow::bail!("unsupported audio sample format {f:?}"),
            };
            stream.play()?;
            crate::okay!("audio", "output {} Hz × {} ch{}", rate, channels, if stereo { " (stereo source)" } else { "" });
            Ok(Self { buf, stereo, max, _stream: Some(stream) })
        }
        #[cfg(not(feature = "audio"))]
        {
            let _ = (stereo, max);
            anyhow::bail!("built without the `audio` feature")
        }
    }

    pub fn push(&self, samples: &[f32]) {
        let mut q = self.buf.lock();
        q.extend(samples.iter().copied());
        // keep latency bounded: when over the limit drop back to 3/4 (one small skip instead of
        // constantly clipping)
        if q.len() > self.max {
            let mut d = q.len() - self.max * 3 / 4;
            if self.stereo { d &= !1; }
            q.drain(..d);
        }
    }

    /// seconds of audio waiting to be played
    pub fn queued_secs(&self) -> f32 {
        self.buf.lock().len() as f32 / AUDIO_RATE as f32 / if self.stereo { 2.0 } else { 1.0 }
    }
}
