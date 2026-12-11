//! Voice notes without their pauses, as clearcut cuts them: Silero VAD v6 at 16 kHz, jumpcutter's
//! SpeechRegionPlanner (hysteresis 0.5 / 0.35, 150 ms kept before speech and 200 ms after (VoiceCut.java), gaps under 180 ms kept), and
//! the kept parts joined with short crossfades at the note's own sample rate.
//!
//! Silero VAD v6 (https://github.com/snakers4/silero-vad, MIT License, Copyright (c) 2020-present Silero
//! Team): the 16 kHz model of silero-vad 6.2.3, run in plain Rust (no ONNX runtime). The weights come from
//! the app (`silero_vad_v6.bin`, written by export_weights.py). Both apps decode and encode the audio with
//! their own platform codecs and call this for everything in between, so a note is cut the same on both.

use std::f64::consts::PI;
use std::sync::OnceLock;

pub const THRESHOLD: f32 = 0.5;
pub const OFFSET_RATIO: f32 = 0.7;
pub const MARGIN_BEFORE_MS: i32 = 150;
pub const MARGIN_AFTER_MS: i32 = 200;
pub const MIN_SILENCE_MS: i32 = 180;
pub const FPS: i32 = 100;
pub const CROSSFADE_MS: i32 = 8;

const WINDOW: usize = 512;
const CONTEXT: usize = 64;
const INPUT: usize = WINDOW + CONTEXT;
const PADDED: usize = INPUT + 64;
const FILTER: usize = 256;
const HOP: usize = 128;
const BINS: usize = FILTER / 2 + 1;
const FRAMES: usize = 4;
const HIDDEN: usize = 128;

/// The Silero VAD v6 16 kHz model.
pub struct Vad {
    w0: Vec<f32>,
    b0: Vec<f32>,
    w1: Vec<f32>,
    b1: Vec<f32>,
    w2: Vec<f32>,
    b2: Vec<f32>,
    w3: Vec<f32>,
    b3: Vec<f32>,
    wih: Vec<f32>,
    whh: Vec<f32>,
    bih: Vec<f32>,
    bhh: Vec<f32>,
    wdec: Vec<f32>,
    bdec: f32,
}

static SHARED: OnceLock<Vad> = OnceLock::new();

impl Vad {
    /// The model from its weight blob: 8-byte magic "S…6…", then 15 tensors as (u32 LE count, f32 LE data).
    pub fn load(blob: &[u8]) -> Option<Vad> {
        if blob.len() < 8 || blob[0] != b'S' || blob[4] != b'6' {
            return None;
        }
        let mut p = 8;
        let mut t: Vec<Vec<f32>> = Vec::with_capacity(15);
        for _ in 0..15 {
            let n = u32::from_le_bytes(blob.get(p..p + 4)?.try_into().ok()?) as usize;
            p += 4;
            let raw = blob.get(p..p + n * 4)?;
            t.push(raw.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect());
            p += n * 4;
        }
        let mut it = t.into_iter();
        let _ = it.next();
        let mut n = || it.next().unwrap();
        Some(Vad {
            w0: n(), b0: n(), w1: n(), b1: n(), w2: n(), b2: n(), w3: n(), b3: n(),
            wih: n(), whh: n(), bih: n(), bhh: n(), wdec: n(), bdec: n()[0],
        })
    }

    /// The model shared by every call (loaded from the first blob given).
    pub fn shared(blob: &[u8]) -> Option<&'static Vad> {
        if let Some(v) = SHARED.get() {
            return Some(v);
        }
        let v = Vad::load(blob)?;
        Some(SHARED.get_or_init(|| v))
    }

    /// One speech probability per 512 samples (the last window zero-padded), state carried across windows.
    pub fn probabilities(&self, pcm16k: &[f32]) -> Vec<f32> {
        let n = pcm16k.len().div_ceil(WINDOW);
        let mut out = vec![0f32; n];
        let mut x = [0f32; PADDED];
        let mut mag = vec![0f32; BINS * FRAMES];
        let (mut e0, mut e1, mut e2, mut e3) = (vec![0f32; 128 * 4], vec![0f32; 64 * 2], vec![0f32; 64], vec![0f32; 128]);
        let (mut h, mut c, mut gates) = (vec![0f32; HIDDEN], vec![0f32; HIDDEN], vec![0f32; 4 * HIDDEN]);
        let (mut re, mut im) = ([0f64; FILTER], [0f64; FILTER]);
        let tables = tables();
        for (w, o) in out.iter_mut().enumerate() {
            // [64 samples of context | 512 new samples], then reflect-padded by 64 on the right.
            x.copy_within(WINDOW..WINDOW + CONTEXT, 0);
            let off = w * WINDOW;
            let len = WINDOW.min(pcm16k.len() - off);
            x[CONTEXT..CONTEXT + len].copy_from_slice(&pcm16k[off..off + len]);
            for v in &mut x[CONTEXT + len..INPUT] {
                *v = 0.0;
            }
            for j in 0..64 {
                x[INPUT + j] = x[INPUT - 2 - j];
            }
            stft(tables, &x, &mut mag, &mut re, &mut im);
            conv(&mag, BINS, 4, &self.w0, &self.b0, 128, 1, &mut e0, 4);
            conv(&e0, 128, 4, &self.w1, &self.b1, 64, 2, &mut e1, 2);
            conv(&e1, 64, 2, &self.w2, &self.b2, 64, 2, &mut e2, 1);
            conv(&e2, 64, 1, &self.w3, &self.b3, 128, 1, &mut e3, 1);
            self.lstm(&e3, &mut h, &mut c, &mut gates);
            let mut s = self.bdec;
            for i in 0..HIDDEN {
                s += self.wdec[i] * h[i].max(0.0);
            }
            *o = (1.0 / (1.0 + (-(s as f64)).exp())) as f32;
        }
        out
    }

    /// PyTorch LSTMCell: gates i, f, g, o.
    fn lstm(&self, x: &[f32], h: &mut [f32], c: &mut [f32], g: &mut [f32]) {
        for r in 0..4 * HIDDEN {
            let mut s = self.bih[r] + self.bhh[r];
            let o = r * HIDDEN;
            for i in 0..HIDDEN {
                s += self.wih[o + i] * x[i] + self.whh[o + i] * h[i];
            }
            g[r] = s;
        }
        for i in 0..HIDDEN {
            let ig = sigmoid(g[i]);
            let fg = sigmoid(g[HIDDEN + i]);
            let gg = (g[2 * HIDDEN + i] as f64).tanh() as f32;
            let og = sigmoid(g[3 * HIDDEN + i]);
            c[i] = fg * c[i] + ig * gg;
            h[i] = og * (c[i] as f64).tanh() as f32;
        }
    }
}

fn sigmoid(v: f32) -> f32 {
    (1.0 / (1.0 + (-(v as f64)).exp())) as f32
}

struct Tables {
    hann: [f64; FILTER],
    cos: [f64; FILTER / 2],
    sin: [f64; FILTER / 2],
    rev: [usize; FILTER],
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = Tables { hann: [0.0; FILTER], cos: [0.0; FILTER / 2], sin: [0.0; FILTER / 2], rev: [0; FILTER] };
        for i in 0..FILTER {
            t.hann[i] = 0.5 - 0.5 * (2.0 * PI * i as f64 / FILTER as f64).cos();
        }
        for k in 0..FILTER / 2 {
            t.cos[k] = (2.0 * PI * k as f64 / FILTER as f64).cos();
            t.sin[k] = -(2.0 * PI * k as f64 / FILTER as f64).sin();
        }
        let bits = FILTER.trailing_zeros();
        for i in 0..FILTER {
            t.rev[i] = ((i as u32).reverse_bits() >> (32 - bits)) as usize;
        }
        t
    })
}

/// |STFT|: 4 frames of 256 samples, hop 128, bins 0..128. The model's STFT basis is a periodic-Hann-windowed
/// DFT, so |FFT(window * x)| gives the same magnitudes.
fn stft(t: &Tables, x: &[f32], mag: &mut [f32], re: &mut [f64; FILTER], im: &mut [f64; FILTER]) {
    for f in 0..FRAMES {
        let base = f * HOP;
        for i in 0..FILTER {
            let r = t.rev[i];
            re[r] = t.hann[i] * x[base + i] as f64;
            im[r] = 0.0;
        }
        let mut size = 2;
        while size <= FILTER {
            let (half, step) = (size >> 1, FILTER / size);
            let mut i = 0;
            while i < FILTER {
                for j in 0..half {
                    let (wr, wi) = (t.cos[j * step], t.sin[j * step]);
                    let (a, b) = (i + j, i + j + half);
                    let tr = wr * re[b] - wi * im[b];
                    let ti = wr * im[b] + wi * re[b];
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
                i += size;
            }
            size <<= 1;
        }
        for k in 0..BINS {
            mag[k * FRAMES + f] = (re[k] * re[k] + im[k] * im[k]).sqrt() as f32;
        }
    }
}

/// Conv1d, kernel 3, padding 1, then ReLU. in/out are [channels][time].
#[allow(clippy::too_many_arguments)]
fn conv(input: &[f32], cin: usize, tin: usize, w: &[f32], b: &[f32], cout: usize, stride: usize, out: &mut [f32], tout: usize) {
    for co in 0..cout {
        for t in 0..tout {
            let mut s = b[co];
            let start = (t * stride) as isize - 1;
            for ci in 0..cin {
                let (wb, ib) = ((co * cin + ci) * 3, ci * tin);
                for k in 0..3 {
                    let p = start + k as isize;
                    if p >= 0 && (p as usize) < tin {
                        s += w[wb + k] * input[ib + p as usize];
                    }
                }
            }
            out[co * tout + t] = s.max(0.0);
        }
    }
}

/// Java's Math.round(double): floor(x + 0.5).
fn jround(x: f64) -> i64 {
    (x + 0.5).floor() as i64
}

/// Pauses to remove, [start, end] in seconds (jumpcutter's SpeechRegionPlanner, as clearcut-web's planSilences).
pub fn plan(probs: &[f32], duration: f64) -> Vec<[f64; 2]> {
    let frames = jround(duration * FPS as f64).max(1) as usize;
    let onset = THRESHOLD;
    let offset = onset * OFFSET_RATIO;
    let mut mask = vec![false; frames];
    let mut speaking = false;
    let np = probs.len();
    for (i, m) in mask.iter_mut().enumerate() {
        let a = np.min((i as f64 / FPS as f64 * 16000.0 / 512.0).floor() as usize);
        let b = np.min((a + 1).max(((i + 1) as f64 / FPS as f64 * 16000.0 / 512.0).floor() as usize));
        let mut p = 0f32;
        for &v in &probs[a..b] {
            if v > p {
                p = v;
            }
        }
        speaking = if speaking { p >= offset } else { p >= onset };
        *m = speaking;
    }
    let before = ((MARGIN_BEFORE_MS * FPS) as f32 / 1000.0 + 0.5).floor().max(0.0) as usize;
    let after = ((MARGIN_AFTER_MS * FPS) as f32 / 1000.0 + 0.5).floor().max(0.0) as usize;
    let mut padded = mask.clone();
    for i in 0..frames {
        if !mask[i] {
            continue;
        }
        for p in &mut padded[i.saturating_sub(before)..frames.min(i + after + 1)] {
            *p = true;
        }
    }
    let min_sil = (((MIN_SILENCE_MS * FPS) as f32 / 1000.0 + 0.5).floor() as usize).max(1);
    let mut i = 0;
    while i < frames {
        // bridge only short internal gaps
        if padded[i] {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < frames && !padded[j] {
            j += 1;
        }
        if i > 0 && j < frames && j - i < min_sil {
            for p in &mut padded[i..j] {
                *p = true;
            }
        }
        i = j;
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < frames {
        if padded[i] {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < frames && !padded[j] {
            j += 1;
        }
        let s = i as f64 / FPS as f64;
        let e = duration.min(j as f64 / FPS as f64);
        if e - s > 0.01 {
            out.push([s, e]);
        }
        i = j;
    }
    out
}

/// What stays, [start, end] in seconds, from the pauses removed.
pub fn keep(cuts: &[[f64; 2]], duration: f64) -> Vec<[f64; 2]> {
    let mut keep = Vec::new();
    let mut t = 0f64;
    for c in cuts {
        if c[0] - t > 0.02 {
            keep.push([t, c[0]]);
        }
        t = t.max(c[1]);
    }
    if duration - t > 0.02 {
        keep.push([t, duration]);
    }
    keep
}

/// A cut note: mono samples at the input rate, the kept source ranges and where each starts in the result.
pub struct Cut {
    pub pcm: Vec<f32>,
    pub sample_rate: u32,
    pub before: f64,
    pub after: f64,
    pub kept: Vec<[f64; 2]>,
    /// Each kept part as {source start, source end, start in the cut audio}, seconds.
    pub segments: Vec<[f64; 3]>,
}

/// The kept parts back to back, each join a short linear crossfade (no clicks).
pub fn splice(pcm: &[f32], sr: u32, keep: &[[f64; 2]], segments: &mut Vec<[f64; 3]>) -> Vec<f32> {
    let sri = sr as i64;
    let fade = (sri * CROSSFADE_MS as i64 / 1000).max(1) as usize;
    let mut parts: Vec<(usize, usize)> = Vec::new();
    let mut total = 0usize;
    for k in keep {
        let a = jround(k[0] * sr as f64).max(0) as usize;
        let b = (jround(k[1] * sr as f64).max(0) as usize).min(pcm.len());
        if b < a + 2 * fade {
            continue;
        }
        parts.push((a, b));
        total += b - a;
    }
    if parts.is_empty() {
        return Vec::new();
    }
    total -= (parts.len() - 1) * fade;
    let mut out = vec![0f32; total];
    let mut o = 0usize;
    let srf = sr as f64;
    for (p, &(a, b)) in parts.iter().enumerate() {
        if p == 0 {
            out[..b - a].copy_from_slice(&pcm[a..b]);
            o = b - a;
            segments.push([a as f64 / srf, b as f64 / srf, 0.0]);
            continue;
        }
        segments.push([a as f64 / srf, b as f64 / srf, (o - fade) as f64 / srf]);
        // Overlap this part's first `fade` samples with the previous part's last `fade` samples.
        let start = o - fade;
        for i in 0..fade {
            let w = (i as f32 + 0.5) / fade as f32;
            out[start + i] = out[start + i] * (1.0 - w) + pcm[a + i] * w;
        }
        out[o..o + (b - a - fade)].copy_from_slice(&pcm[a + fade..b]);
        o += b - a - fade;
    }
    out
}

/// The kept parts of `audio` (e.g. the same note without its background noise, laid on the cut planned
/// from the original).
pub fn cut_with(audio: &[f32], sample_rate: u32, kept: Vec<[f64; 2]>) -> Cut {
    let mut segments = Vec::new();
    let pcm = splice(audio, sample_rate, &kept, &mut segments);
    let after = pcm.len() as f64 / sample_rate as f64;
    Cut { pcm, sample_rate, before: audio.len() as f64 / sample_rate as f64, after, kept, segments }
}

/// The note without its pauses.
pub fn cut(vad: &Vad, pcm: &[f32], sample_rate: u32) -> Cut {
    let resampled;
    let pcm16k = if sample_rate == 16000 {
        pcm
    } else {
        resampled = resample(pcm, sample_rate, 16000);
        &resampled
    };
    let probs = vad.probabilities(pcm16k);
    let duration = pcm.len() as f64 / sample_rate as f64;
    cut_with(pcm, sample_rate, keep(&plan(&probs, duration), duration))
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

/// Linear interpolation, for rate pairs whose exact kernels would be too large.
fn resample_linear(x: &[f32], orig: u32, target: u32) -> Vec<f32> {
    if x.is_empty() {
        return Vec::new();
    }
    let out_len = (x.len() as f64 * target as f64 / orig as f64).ceil() as usize;
    let step = orig as f64 / target as f64;
    (0..out_len)
        .map(|i| {
            let p = i as f64 * step;
            let k = p as usize;
            let f = (p - k as f64) as f32;
            let a = x[k.min(x.len() - 1)];
            let b = x[(k + 1).min(x.len() - 1)];
            a + (b - a) * f
        })
        .collect()
}

/// torchaudio.functional.resample (sinc_interp_hann, lowpass_filter_width 6, rolloff 0.99).
pub fn resample(x: &[f32], orig: u32, target: u32) -> Vec<f32> {
    if orig == target || orig == 0 || target == 0 || orig > 384_000 || target > 384_000 {
        return x.to_vec();
    }
    let g = gcd(orig, target);
    let (o, n) = ((orig / g) as usize, (target / g) as usize);
    let lpw = 6i32;
    let base = o.min(n) as f64 * 0.99;
    let width = (lpw as f64 * o as f64 / base).ceil() as usize;
    let klen = 2 * width + o;
    // Rates with no common factor (a file at 44101 Hz) would need one kernel per output phase,
    // gigabytes of them: those are interpolated linearly instead.
    if n.checked_mul(klen).is_none_or(|t| t > 1 << 22) {
        return resample_linear(x, orig, target);
    }
    let mut kernels = vec![0f32; n * klen];
    let scale = base / o as f64;
    for j in 0..n {
        for i in 0..klen {
            let idx = (i as f64 - width as f64) / o as f64;
            let mut t = (-(j as f64) / n as f64 + idx) * base;
            t = t.clamp(-(lpw as f64), lpw as f64);
            let mut window = (t * PI / lpw as f64 / 2.0).cos();
            window *= window;
            t *= PI;
            let k = if t == 0.0 { 1.0 } else { t.sin() / t };
            kernels[j * klen + i] = (k * window * scale) as f32;
        }
    }
    let len = x.len();
    // waveform padded by (width, width + orig), conv1d stride orig, then interleave the n phases.
    let pad_len = len + 2 * width + o;
    let mut pad = vec![0f32; pad_len];
    pad[width..width + len].copy_from_slice(x);
    let frames = (pad_len - klen) / o + 1;
    let out_len = (n as f64 * len as f64 / o as f64).ceil() as usize;
    // Only taps with |t| < 6 zero crossings are non-zero.
    let mut from = vec![0usize; n];
    let mut to = vec![0usize; n];
    for j in 0..n {
        let kb = j * klen;
        let (mut a, mut b) = (0, klen);
        while a < b && kernels[kb + a] == 0.0 {
            a += 1;
        }
        while b > a && kernels[kb + b - 1] == 0.0 {
            b -= 1;
        }
        from[j] = a;
        to[j] = b;
    }
    let mut out = vec![0f32; out_len];
    for f in 0..frames {
        let base0 = f * o;
        for j in 0..n {
            let idx = f * n + j;
            if idx >= out_len {
                break;
            }
            let mut s = 0f32;
            let kb = j * klen;
            for i in from[j]..to[j] {
                s += kernels[kb + i] * pad[base0 + i];
            }
            out[idx] = s;
        }
    }
    out
}

/// The kept parts of a note, [start, end] in seconds, from the shared model (None before `Vad::shared` loaded it).
pub fn plan_keep(pcm: &[f32], sample_rate: u32) -> Option<Vec<[f64; 2]>> {
    let vad = SHARED.get()?;
    let resampled;
    let pcm16k = if sample_rate == 16000 {
        pcm
    } else {
        resampled = resample(pcm, sample_rate, 16000);
        &resampled
    };
    let duration = pcm.len() as f64 / sample_rate as f64;
    Some(keep(&plan(&vad.probabilities(pcm16k), duration), duration))
}#[test]
    fn coprime_rates_do_not_allocate_gigabytes() {
        let x = vec![0.5f32; 44101];
        let y = resample(&x, 44101, 48000);
        assert_eq!(y.len(), 48000);
        assert!(resample(&x, 0, 16000).len() == x.len());
    }

    
