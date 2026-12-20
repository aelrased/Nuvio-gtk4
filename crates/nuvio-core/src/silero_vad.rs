//! Silero VAD (v5/v6), the neural voice detector, for subtitle sync by ear
//! ([`crate::autosync_audio`]): which moments of a film's sound hold someone speaking.
//!
//! It tells speech from music and noise far better than the WebRTC detector in
//! [`crate::voice_activity`] it complements: that one marks most loud sound as speech, so it
//! refuses films with music under the dialogue. WebRTC stays as the fallback when the Silero
//! model cannot be read (see `speech_in` in `nuvio_app::audio_sync`).
//!
//! The network follows whisper.cpp's own Silero (`src/whisper.cpp`, `whisper_vad_build_graph`
//! and its ggml conversion): 512 samples (32 ms at 16 kHz) at a time, padded by reflection, a
//! short spectrum, four convolutions, an LSTM of 128 cells carried from one window to the
//! next, and the chance that someone speaks. This is a Rust port of VyseTV's Dart
//! `silero_vad.dart`; the ggml weights in `assets/models/silero/` are Silero's (MIT licence,
//! see the LICENSE.txt beside them), as converted by whisper.cpp.
//!
//! [`SileroVad::probabilities`] keeps no state between calls (the LSTM starts afresh), so one
//! parsed model serves any number of stretches from any thread.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The bundled ggml Silero model (v6.2.0, 885,098 bytes), embedded so both shells carry it
/// without packaging changes.
static BUNDLED_MODEL: &[u8] = include_bytes!("../assets/models/silero/ggml-silero-v6.2.0.bin");

/// Silero's weights, read from a ggml file. Parse once; [`SileroVad::probabilities`] keeps no
/// state of its own between calls.
pub struct SileroVad {
    window: usize,
    basis: Vec<f32>,
    conv: Vec<Conv>,
    w_ih: Vec<f32>,
    b_ih: Vec<f32>,
    w_hh: Vec<f32>,
    b_hh: Vec<f32>,
    w_out: Vec<f32>,
    b_out: f32,
    hidden: usize,
}

struct Conv {
    w: Vec<f32>,
    b: Vec<f32>,
    inputs: usize,
    outputs: usize,
    kernel: usize,
    stride: usize,
}

impl Conv {
    /// `[x]`: `[inputs][length]`; padded by 1 at each side, then ReLU.
    fn run(&self, x: &[f32], length: usize) -> (Vec<f32>, usize) {
        const PAD: usize = 1;
        if length + 2 * PAD < self.kernel {
            return (Vec::new(), 0);
        }
        let out_length = (length + 2 * PAD - self.kernel) / self.stride + 1;
        let mut y = vec![0.0f32; self.outputs * out_length];
        for o in 0..self.outputs {
            for t in 0..out_length {
                let mut s = self.b[o];
                let base = t as isize * self.stride as isize - PAD as isize;
                for i in 0..self.inputs {
                    let w_row = (o * self.inputs + i) * self.kernel;
                    let x_row = i * length;
                    for k in 0..self.kernel {
                        let at = base + k as isize;
                        if at >= 0 && (at as usize) < length {
                            s += self.w[w_row + k] * x[x_row + at as usize];
                        }
                    }
                }
                y[o * out_length + t] = if s > 0.0 { s } else { 0.0 };
            }
        }
        (y, out_length)
    }
}

const MAGIC: u32 = 0x6767_6d6c; // 'ggml'

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn i32(&mut self) -> Result<i32, String> {
        let slice = self.bytes.get(self.at..self.at + 4).ok_or("Silero model: truncated")?;
        self.at += 4;
        Ok(i32::from_le_bytes(slice.try_into().unwrap()))
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(self.i32()? as u32)
    }

    fn skip(&mut self, n: usize) -> Result<(), String> {
        self.at = self.at.checked_add(n).filter(|at| *at <= self.bytes.len()).ok_or("Silero model: truncated")?;
        Ok(())
    }
}

impl SileroVad {
    /// Reads whisper.cpp's ggml Silero file; `Err` for anything else.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let mut r = Reader { bytes, at: 0 };
        if r.u32()? != MAGIC {
            return Err("Silero model: not a ggml Silero model".into());
        }
        let type_length = r.i32()? as usize;
        r.skip(type_length + 12)?; // model type, then its version
        let window = r.i32()?;
        r.i32()?; // n_context (whisper.cpp doesn't use it)
        let layers = r.i32()?;
        if layers != 4 {
            return Err(format!("Silero model: expected 4 encoder layers, found {layers}"));
        }
        if window <= 0 {
            return Err("Silero model: bad window size".into());
        }
        let mut shapes = Vec::with_capacity(4);
        for _ in 0..4 {
            shapes.push((r.i32()?, r.i32()?, r.i32()?));
        }
        let lstm_in = r.i32()?;
        let hidden = r.i32()?;
        r.skip(8)?; // final_conv_in, final_conv_out
        if lstm_in != 128 {
            return Err(format!("Silero model: unexpected LSTM input size {lstm_in}"));
        }
        if hidden <= 0 {
            return Err("Silero model: bad hidden size".into());
        }

        let mut tensors: HashMap<String, Vec<f32>> = HashMap::new();
        while r.at + 12 <= bytes.len() {
            let dims = r.i32()? as usize;
            let name_len = r.i32()? as usize;
            let tensor_type = r.i32()?;
            let mut count: usize = 1;
            for _ in 0..dims {
                count = count.checked_mul(r.i32()? as usize).ok_or("Silero model: tensor too large")?;
            }
            let name_bytes = bytes.get(r.at..r.at + name_len).ok_or("Silero model: truncated tensor name")?;
            let name = String::from_utf8_lossy(name_bytes).into_owned();
            r.skip(name_len)?;
            let mut values = Vec::with_capacity(count);
            match tensor_type {
                0 => {
                    for _ in 0..count {
                        let slice = bytes.get(r.at..r.at + 4).ok_or("Silero model: truncated tensor")?;
                        values.push(f32::from_le_bytes(slice.try_into().unwrap()));
                        r.at += 4;
                    }
                }
                1 => {
                    for _ in 0..count {
                        let slice = bytes.get(r.at..r.at + 2).ok_or("Silero model: truncated tensor")?;
                        values.push(half_to_f32(u16::from_le_bytes(slice.try_into().unwrap())));
                        r.at += 2;
                    }
                }
                other => return Err(format!("Silero model: tensor {name} has type {other}")),
            }
            tensors.insert(name, values);
        }

        let t = |name: &str| -> Result<Vec<f32>, String> {
            tensors.get(&format!("_model.{name}")).cloned().ok_or_else(|| format!("Silero model: missing {name}"))
        };
        let hidden = hidden as usize;
        Ok(Self {
            window: window as usize,
            basis: t("stft.forward_basis_buffer")?,
            conv: (0..4)
                .map(|l| {
                    let (inputs, outputs, kernel) = shapes[l];
                    Ok(Conv {
                        w: t(&format!("encoder.{l}.reparam_conv.weight"))?,
                        b: t(&format!("encoder.{l}.reparam_conv.bias"))?,
                        inputs: inputs as usize,
                        outputs: outputs as usize,
                        kernel: kernel as usize,
                        stride: if l == 1 || l == 2 { 2 } else { 1 },
                    })
                })
                .collect::<Result<Vec<_>, String>>()?,
            w_ih: t("decoder.rnn.weight_ih")?,
            b_ih: t("decoder.rnn.bias_ih")?,
            w_hh: t("decoder.rnn.weight_hh")?,
            b_hh: t("decoder.rnn.bias_hh")?,
            w_out: t("decoder.decoder.2.weight")?,
            b_out: t("decoder.decoder.2.bias")?[0],
            hidden,
        })
    }

    /// Samples (16 kHz) in each window: one probability each.
    pub fn window(&self) -> usize {
        self.window
    }

    /// The chance that someone speaks in each [`SileroVad::window`] samples of `pcm` (16 kHz
    /// mono, -1..1), the last window padded with silence; the LSTM starts afresh for each call.
    pub fn probabilities(&self, pcm: &[f32]) -> Vec<f32> {
        let window = self.window;
        let n = pcm.len().div_ceil(window.max(1));
        let mut out = vec![0.0f32; n];
        const PAD: usize = 64;
        const FFT: usize = 256;
        const HOP: usize = 128;
        const BINS: usize = 129;
        let padded_len = window + 2 * PAD;
        let frames = (padded_len - FFT) / HOP + 1; // 4
        let mut padded = vec![0.0f32; padded_len];
        let mut spectrum = vec![0.0f32; BINS * frames];
        let mut h = vec![0.0f32; self.hidden];
        let mut c = vec![0.0f32; self.hidden];
        let mut gates = vec![0.0f32; 4 * self.hidden];
        let mut x = vec![0.0f32; self.hidden];
        for w in 0..n {
            let from = w * window;
            // The window (silence past the end), reflected 64 samples out at each side.
            for k in 0..window {
                let s = from + k;
                padded[PAD + k] = if s < pcm.len() { pcm[s] } else { 0.0 };
            }
            for k in 0..PAD {
                padded[PAD - 1 - k] = padded[PAD + 1 + k];
                padded[PAD + window + k] = padded[PAD + window - 2 - k];
            }
            // The spectrum's size: sqrt(real² + imaginary²), 129 bins × 4 frames.
            for b in 0..BINS {
                let re = b * FFT;
                let im = (b + BINS) * FFT;
                for f in 0..frames {
                    let o = f * HOP;
                    let (mut real, mut imag) = (0.0f32, 0.0f32);
                    for k in 0..FFT {
                        let v = padded[o + k];
                        real += self.basis[re + k] * v;
                        imag += self.basis[im + k] * v;
                    }
                    spectrum[b * frames + f] = (real * real + imag * imag).sqrt();
                }
            }
            let mut cur = std::mem::take(&mut spectrum);
            let mut length = frames;
            for layer in &self.conv {
                let (next, next_len) = layer.run(&cur, length);
                cur = next;
                length = next_len;
            }
            spectrum = vec![0.0f32; BINS * frames];
            for k in 0..self.hidden {
                x[k] = cur[k * length]; // (its first step)
            }
            // LSTM: input, forget, cell and output gates.
            for g in 0..4 * self.hidden {
                let mut s = self.b_ih[g] + self.b_hh[g];
                let row = g * self.hidden;
                for k in 0..self.hidden {
                    s += self.w_ih[row + k] * x[k] + self.w_hh[row + k] * h[k];
                }
                gates[g] = s;
            }
            let mut p = self.b_out;
            for k in 0..self.hidden {
                let ig = sigmoid(gates[k]);
                let fg = sigmoid(gates[self.hidden + k]);
                let cg = gates[2 * self.hidden + k].tanh();
                let og = sigmoid(gates[3 * self.hidden + k]);
                c[k] = fg * c[k] + ig * cg;
                h[k] = og * c[k].tanh();
                if h[k] > 0.0 {
                    p += self.w_out[k] * h[k];
                }
            }
            out[w] = sigmoid(p);
        }
        out
    }

    /// Speech in `pcm` (16 kHz mono, 16-bit), 10 ms at a time: 1 where someone speaks.
    /// Silero's own way from chances to speech: it starts at 0.5, ends below 0.35 after
    /// 100 ms, a bit under a quarter of a second doesn't count, and each part is widened by
    /// 30 ms.
    pub fn detect_speech(&self, pcm: &[i16]) -> Vec<u8> {
        self.detect_speech_at(pcm, 0.5)
    }

    fn detect_speech_at(&self, pcm: &[i16], threshold: f32) -> Vec<u8> {
        let f: Vec<f32> = pcm.iter().map(|s| *s as f32 / 32768.0).collect();
        speech_from(&self.probabilities(&f), pcm.len() as f64 / 16_000.0, self.window as f64 / 16_000.0, threshold)
    }
}

/// Per 10 ms of `seconds` of sound, 1 where someone speaks, from Silero's chances (`step`
/// seconds each): Silero's `get_speech_timestamps` rules.
pub fn speech_from(probs: &[f32], seconds: f64, step: f64, threshold: f32) -> Vec<u8> {
    let mut out = vec![0u8; (seconds * 100.0).ceil().max(0.0) as usize];
    let low = threshold - 0.15;
    const MIN_SILENCE: f64 = 0.1;
    let mut start: Option<f64> = None;
    let mut quiet_since: Option<f64> = None;
    for (i, &p) in probs.iter().enumerate() {
        let t = i as f64 * step;
        if p >= threshold {
            if start.is_none() {
                start = Some(t);
            }
            quiet_since = None;
        } else if start.is_some() && p < low {
            let qs = *quiet_since.get_or_insert(t);
            if t + step - qs >= MIN_SILENCE {
                mark(&mut out, start.unwrap(), qs);
                start = None;
                quiet_since = None;
            }
        }
    }
    if let Some(s) = start {
        mark(&mut out, s, quiet_since.unwrap_or(probs.len() as f64 * step));
    }
    out
}

fn mark(out: &mut [u8], a: f64, b: f64) {
    const MIN_SPEECH: f64 = 0.25;
    const PAD: f64 = 0.03;
    if b - a < MIN_SPEECH {
        return;
    }
    let i0 = (((a - PAD) * 100.0).floor() as isize).max(0).min(out.len() as isize) as usize;
    let i1 = (((b + PAD) * 100.0).ceil() as isize).max(0).min(out.len() as isize) as usize;
    for slot in out.iter_mut().take(i1).skip(i0) {
        *slot = 1;
    }
}

fn sigmoid(v: f32) -> f32 {
    1.0 / (1.0 + (-v).exp())
}

fn half_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0f32 } else { 1.0 };
    let exp = ((h >> 10) & 0x1f) as i32;
    let frac = (h & 0x3ff) as f32;
    if exp == 0 {
        sign * frac * 2f32.powi(-24)
    } else if exp == 31 {
        if frac == 0.0 { f32::INFINITY * sign } else { f32::NAN }
    } else {
        sign * (1.0 + frac / 1024.0) * 2f32.powi(exp - 15)
    }
}

/// The bundled Silero model, parsed once (`None` only if the embedded bytes do not parse).
pub fn bundled() -> Option<&'static SileroVad> {
    static MODEL: OnceLock<Option<SileroVad>> = OnceLock::new();
    MODEL.get_or_init(|| SileroVad::parse(BUNDLED_MODEL).ok()).as_ref()
}

/// Speech in `pcm` (16 kHz mono, 16-bit) by the bundled Silero model, 10 ms at a time:
/// `None` when the bundled model could not be read, so callers fall back to the WebRTC
/// detector in [`crate::voice_activity`].
pub fn detect_speech_bundled(pcm: &[i16]) -> Option<Vec<u8>> {
    bundled().map(|model| model.detect_speech(pcm))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_decode() {
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xbc00), -1.0);
        assert_eq!(half_to_f32(0x0000), 0.0);
        assert_eq!(half_to_f32(0x0001), 2f32.powi(-24));
        assert!(half_to_f32(0x7c00).is_infinite());
        assert!(half_to_f32(0x7e00).is_nan());
    }

    #[test]
    fn bundled_model_parses() {
        let model = bundled().expect("bundled Silero model must parse");
        assert_eq!(model.window(), 512);
        assert_eq!(model.hidden, 128);
        assert_eq!(model.basis.len(), 258 * 256);
        let shapes: Vec<(usize, usize, usize, usize)> = model.conv.iter().map(|c| (c.inputs, c.outputs, c.kernel, c.stride)).collect();
        assert_eq!(shapes, [(129, 128, 3, 1), (128, 64, 3, 2), (64, 64, 3, 2), (64, 128, 3, 1)]);
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(SileroVad::parse(b"nope").is_err());
        assert!(SileroVad::parse(&BUNDLED_MODEL[..100]).is_err());
    }

    #[test]
    fn silence_has_no_speech() {
        let model = bundled().unwrap();
        let pcm = vec![0i16; 16_000];
        let f: Vec<f32> = pcm.iter().map(|s| *s as f32 / 32768.0).collect();
        let probs = model.probabilities(&f);
        assert_eq!(probs.len(), 32); // 16000 / 512, rounded up
        assert!(probs.iter().all(|p| p.is_finite() && (0.0..=1.0).contains(p)), "{probs:?}");
        let speech = model.detect_speech(&pcm);
        assert_eq!(speech.len(), 100);
        assert!(speech.iter().all(|s| *s == 0), "silence must not be speech");
    }

    #[test]
    fn speech_from_marks_long_parts_only() {
        // 30 steps of 10 ms at 0.9, then quiet: 0.30 s of speech counts (>= 0.25 s).
        let mut probs = vec![0.0f32; 100];
        for p in probs.iter_mut().take(30) {
            *p = 0.9;
        }
        let marked = speech_from(&probs, 1.0, 0.01, 0.5);
        assert_eq!(marked.len(), 100);
        assert!(marked[..33].iter().all(|s| *s == 1), "{marked:?}");
        assert_eq!(marked[33], 0);
        // 10 steps of 10 ms: under a quarter of a second, dropped.
        let mut probs = vec![0.0f32; 100];
        for p in probs.iter_mut().take(10) {
            *p = 0.9;
        }
        let marked = speech_from(&probs, 1.0, 0.01, 0.5);
        assert!(marked.iter().all(|s| *s == 0), "{marked:?}");
    }
}
