//! Tape saturation: what recording onto analog tape does to a track.
//!
//! The model is the classic one for a tape machine's record and play path:
//!
//! 1. **Pre-emphasis** (record EQ): the highs are boosted before the tape.
//! 2. **Saturation** of the tape itself: a soft, slightly asymmetric curve
//!    (tanh with a bias), run at twice the sample rate so the harmonics it adds
//!    do not fold back as aliasing.
//! 3. **De-emphasis** (play EQ): the highs are cut back by the same amount.
//!    Quiet material comes out flat; loud highs saturated first, which is the
//!    soft top end and transient squash of tape.
//! 4. **Head bump**: a gentle lift in the low end from the play head.
//! 5. A slight **high roll-off**, and a DC blocker (the asymmetry adds DC).
//!
//! No noise and no wow or flutter. Small signals pass at unity gain, so the
//! mode changes the character, not the balance. Real time safe: no allocation.

use crate::protocol::TapeMode;

/// Half-band low-pass for the 2× oversampling, in taps (odd).
const TAPS: usize = 31;
const PHASE: usize = TAPS.div_ceil(2); // taps per polyphase branch

/// The sound of one mode.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Voice {
    /// Gain into the saturator. At 1.0 the curve starts bending near full scale.
    drive: f32,
    /// Offset of the curve: even harmonics.
    bias: f32,
    /// Record pre-emphasis (and play de-emphasis), dB, shelf above `EMPHASIS_HZ`.
    emphasis_db: f32,
    /// Head bump, dB at `BUMP_HZ`.
    bump_db: f32,
    /// High roll-off corner.
    rolloff_hz: f32,
}

const EMPHASIS_HZ: f32 = 3_000.0;
const BUMP_HZ: f32 = 65.0;
const DC_HZ: f32 = 8.0;

fn voice(mode: TapeMode) -> Voice {
    match mode {
        TapeMode::Off => Voice { drive: 1.0, bias: 0.0, emphasis_db: 0.0, bump_db: 0.0, rolloff_hz: 20_000.0 },
        TapeMode::Light => Voice { drive: 1.2, bias: 0.05, emphasis_db: 2.0, bump_db: 0.7, rolloff_hz: 19_000.0 },
        TapeMode::Hot => Voice { drive: 1.8, bias: 0.08, emphasis_db: 3.0, bump_db: 1.0, rolloff_hz: 17_500.0 },
        TapeMode::Distorted => Voice { drive: 3.2, bias: 0.15, emphasis_db: 5.0, bump_db: 1.8, rolloff_hz: 15_000.0 },
    }
}

/// A biquad (transposed direct form II).
#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn set(&mut self, b: [f64; 3], a: [f64; 3]) {
        self.b0 = (b[0] / a[0]) as f32;
        self.b1 = (b[1] / a[0]) as f32;
        self.b2 = (b[2] / a[0]) as f32;
        self.a1 = (a[1] / a[0]) as f32;
        self.a2 = (a[2] / a[0]) as f32;
    }

    // RBJ cookbook filters.
    fn high_shelf(&mut self, rate: f64, hz: f64, db: f64) {
        let a = 10f64.powf(db / 40.0);
        let w = std::f64::consts::TAU * hz / rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / 2.0 * 2f64.sqrt(); // shelf slope 1
        let k = 2.0 * a.sqrt() * alpha;
        self.set(
            [
                a * ((a + 1.0) + (a - 1.0) * cos + k),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - k),
            ],
            [(a + 1.0) - (a - 1.0) * cos + k, 2.0 * ((a - 1.0) - (a + 1.0) * cos), (a + 1.0) - (a - 1.0) * cos - k],
        );
    }

    fn peak(&mut self, rate: f64, hz: f64, q: f64, db: f64) {
        let a = 10f64.powf(db / 40.0);
        let w = std::f64::consts::TAU * hz / rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
        self.set([1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a], [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a]);
    }

    fn lowpass(&mut self, rate: f64, hz: f64) {
        let w = std::f64::consts::TAU * hz.min(rate * 0.45) / rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        self.set([(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0], [1.0 + alpha, -2.0 * cos, 1.0 - alpha]);
    }

    fn highpass(&mut self, rate: f64, hz: f64) {
        let w = std::f64::consts::TAU * hz / rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        self.set([(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0], [1.0 + alpha, -2.0 * cos, 1.0 - alpha]);
    }

    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Windowed-sinc half-band low-pass at a quarter of the doubled rate, split
/// into its two polyphase branches.
fn halfband() -> [[f32; PHASE]; 2] {
    let mut h = [0f64; TAPS];
    let mid = (TAPS / 2) as f64;
    for (i, v) in h.iter_mut().enumerate() {
        let n = i as f64 - mid;
        let sinc = if n == 0.0 { 0.5 } else { (std::f64::consts::PI * n / 2.0).sin() / (std::f64::consts::PI * n) };
        let blackman = 0.42 - 0.5 * (std::f64::consts::TAU * i as f64 / (TAPS - 1) as f64).cos()
            + 0.08 * (2.0 * std::f64::consts::TAU * i as f64 / (TAPS - 1) as f64).cos();
        *v = sinc * blackman;
    }
    let sum: f64 = h.iter().sum();
    let mut out = [[0f32; PHASE]; 2];
    for (i, v) in h.iter().enumerate() {
        out[i % 2][i / 2] = (v / sum) as f32;
    }
    out
}

/// A fast tanh-like curve (a Padé approximant): exact slope 1 at 0, reaches 1
/// at ±3 with a flat slope, so it joins the clamp smoothly.
#[inline]
fn soft_tanh(x: f32) -> f32 {
    let x = x.clamp(-3.0, 3.0);
    let x2 = x * x;
    x * (27.0 + x2) / (27.0 + 9.0 * x2)
}

/// Tape saturation for one track.
#[derive(Debug, Clone)]
pub struct Tape {
    rate: f64,
    mode: TapeMode,
    voice: Voice,
    /// The curve at the bias point, and the gain that brings its slope there
    /// back to 1.
    offset: f32,
    norm: f32,
    pre: Biquad,
    de: Biquad,
    bump: Biquad,
    rolloff: Biquad,
    dc: Biquad,
    /// The half-band filter's taps: the even ones, and the one in the middle
    /// (all other odd taps are zero, which halves the work).
    even: [f32; PHASE],
    center: f32,
    /// Recent input (for upsampling) and doubled-rate samples (for
    /// downsampling) in rings stored twice over, so the newest `N` are always
    /// one contiguous slice from the write position.
    up: [f32; 2 * PHASE],
    up_at: usize,
    down: [f32; 2 * TAPS],
    down_at: usize,
}

impl Tape {
    pub fn new(sample_rate: u32) -> Self {
        let mut tape = Tape {
            rate: sample_rate.max(1) as f64,
            mode: TapeMode::Off,
            voice: voice(TapeMode::Off),
            offset: 0.0,
            norm: 1.0,
            pre: Biquad::default(),
            de: Biquad::default(),
            bump: Biquad::default(),
            rolloff: Biquad::default(),
            dc: Biquad::default(),
            even: halfband()[0],
            center: halfband()[1][TAPS / 2 / 2],
            up: [0.0; 2 * PHASE],
            up_at: 0,
            down: [0.0; 2 * TAPS],
            down_at: 0,
        };
        tape.set_mode(TapeMode::default());
        tape
    }

    fn set_mode(&mut self, mode: TapeMode) {
        let v = voice(mode);
        let rate = self.rate;
        self.mode = mode;
        self.voice = v;
        self.offset = soft_tanh(v.bias);
        // Slope of the curve at the bias: 9 (9 − b²)² / (27 + 9 b²)².
        let b2 = v.bias * v.bias;
        let slope = 9.0 * (9.0 - b2) * (9.0 - b2) / ((27.0 + 9.0 * b2) * (27.0 + 9.0 * b2));
        self.norm = 1.0 / (v.drive * slope);
        self.pre.high_shelf(rate, EMPHASIS_HZ as f64, v.emphasis_db as f64);
        self.de.high_shelf(rate, EMPHASIS_HZ as f64, -v.emphasis_db as f64);
        self.bump.peak(rate, BUMP_HZ as f64, 0.9, v.bump_db as f64);
        self.rolloff.lowpass(rate, v.rolloff_hz as f64);
        self.dc.highpass(rate, DC_HZ as f64);
    }

    /// Clear the filter memory (after a jump, so no old audio rings on).
    pub fn reset(&mut self) {
        for f in [&mut self.pre, &mut self.de, &mut self.bump, &mut self.rolloff, &mut self.dc] {
            f.z1 = 0.0;
            f.z2 = 0.0;
        }
        self.up = [0.0; 2 * PHASE];
        self.down = [0.0; 2 * TAPS];
    }

    #[inline]
    fn saturate(&self, x: f32) -> f32 {
        (soft_tanh(self.voice.drive * x + self.voice.bias) - self.offset) * self.norm
    }

    /// Run a block through the tape, in place. `Off` leaves it untouched.
    pub fn process(&mut self, mode: TapeMode, buf: &mut [f32]) {
        if mode != self.mode {
            self.set_mode(mode);
            self.reset();
        }
        if mode == TapeMode::Off {
            return;
        }
        for s in buf.iter_mut() {
            let x = self.pre.run(*s);
            // Upsample: two outputs per input, one per polyphase branch (×2
            // for the zeros stuffed in between). The odd branch is the middle
            // tap alone: a plain delay.
            self.up_at = if self.up_at == 0 { PHASE - 1 } else { self.up_at - 1 };
            self.up[self.up_at] = x;
            self.up[self.up_at + PHASE] = x;
            let recent = &self.up[self.up_at..self.up_at + PHASE];
            let a: f32 = 2.0 * self.even.iter().zip(recent).map(|(h, u)| h * u).sum::<f32>();
            let b = 2.0 * self.center * recent[TAPS / 2 / 2];
            for v in [a, b] {
                let v = self.saturate(v);
                self.down_at = if self.down_at == 0 { TAPS - 1 } else { self.down_at - 1 };
                self.down[self.down_at] = v;
                self.down[self.down_at + TAPS] = v;
            }
            // Downsample: filter, keep every other sample.
            let recent = &self.down[self.down_at..self.down_at + TAPS];
            let y = self.even.iter().zip(recent.iter().step_by(2)).map(|(h, d)| h * d).sum::<f32>()
                + self.center * recent[TAPS / 2];
            let y = self.de.run(y);
            let y = self.bump.run(y);
            let y = self.rolloff.run(y);
            *s = self.dc.run(y);
        }
    }

    /// Delay the oversampling filters add, in frames.
    pub const LATENCY: usize = TAPS / 2;
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn sine(hz: f32, amp: f32, frames: usize) -> Vec<f32> {
        (0..frames).map(|i| amp * (std::f32::consts::TAU * hz * i as f32 / RATE as f32).sin()).collect()
    }

    /// Run a signal through and return its tail (after the filters settle).
    fn run(mode: TapeMode, input: &[f32]) -> Vec<f32> {
        let mut tape = Tape::new(RATE);
        let mut buf = input.to_vec();
        for block in buf.chunks_mut(256) {
            tape.process(mode, block);
        }
        buf[RATE as usize / 2..].to_vec()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    fn db(x: f32) -> f32 {
        20.0 * x.log10()
    }

    /// Level of one frequency in a signal (a single DFT bin), as amplitude.
    fn tone(x: &[f32], hz: f32) -> f32 {
        let (mut re, mut im) = (0f64, 0f64);
        for (i, v) in x.iter().enumerate() {
            let w = std::f64::consts::TAU * hz as f64 * i as f64 / RATE as f64;
            re += *v as f64 * w.cos();
            im += *v as f64 * w.sin();
        }
        (2.0 * (re * re + im * im).sqrt() / x.len() as f64) as f32
    }

    #[test]
    fn off_leaves_the_audio_untouched() {
        let input = sine(440.0, 0.9, RATE as usize);
        let mut buf = input.clone();
        Tape::new(RATE).process(TapeMode::Off, &mut buf);
        assert_eq!(buf, input);
    }

    #[test]
    fn quiet_material_passes_at_unity() {
        for mode in [TapeMode::Light, TapeMode::Hot, TapeMode::Distorted] {
            for hz in [1_000.0, 8_000.0] {
                let input = sine(hz, 0.01, RATE as usize);
                let gain = db(rms(&run(mode, &input)) / rms(&input[RATE as usize / 2..]));
                assert!(gain.abs() < 0.6, "{mode:?} {hz} Hz: {gain:.2} dB");
            }
        }
    }

    #[test]
    fn each_mode_squashes_loud_material_more() {
        let squash = |mode, amp| {
            let input = sine(1_000.0, amp, RATE as usize);
            db(rms(&run(mode, &input)) / rms(&input[RATE as usize / 2..]))
        };
        let light = squash(TapeMode::Light, 0.5);
        let hot = squash(TapeMode::Hot, 0.5);
        let distorted = squash(TapeMode::Distorted, 0.5);
        assert!(light < -0.3 && light > -1.0, "light at −6 dBFS is subtle: {light:.2} dB");
        assert!(hot < light - 0.4 && hot > -2.0, "hot: {hot:.2} dB");
        assert!(distorted < hot - 1.5, "distorted: {distorted:.2} dB");
        // Loud highs saturate sooner than loud mids (pre-emphasis).
        let input = sine(8_000.0, 0.5, RATE as usize);
        let highs = db(rms(&run(TapeMode::Light, &input)) / rms(&input[RATE as usize / 2..]));
        assert!(highs < light, "highs {highs:.2} dB vs mids {light:.2} dB");
    }

    #[test]
    fn adds_warm_harmonics_without_aliasing() {
        let out = run(TapeMode::Light, &sine(1_000.0, 0.5, RATE as usize));
        let fundamental = tone(&out, 1_000.0);
        let second = db(tone(&out, 2_000.0) / fundamental);
        let third = db(tone(&out, 3_000.0) / fundamental);
        assert!(second > -60.0 && second < -20.0, "2nd harmonic {second:.1} dB");
        assert!(third > -50.0 && third < -15.0, "3rd harmonic {third:.1} dB");
        // A high tone's harmonics lie above Nyquist: they must not fold back.
        let out = run(TapeMode::Distorted, &sine(15_000.0, 0.5, RATE as usize));
        let alias = db(tone(&out, 3_000.0) / tone(&out, 15_000.0)); // 3 × 15 kHz − 2 × 24 kHz... folds to 3 kHz
        assert!(alias < -40.0, "aliasing {alias:.1} dB");
    }

    #[test]
    fn head_bump_lifts_the_lows() {
        let low = run(TapeMode::Light, &sine(BUMP_HZ, 0.01, RATE as usize));
        let gain = db(rms(&low) / (0.01 / 2f32.sqrt()));
        assert!(gain > 0.4 && gain < 1.1, "{gain:.2} dB");
    }

    #[test]
    fn stays_bounded_on_full_scale() {
        let square: Vec<f32> = (0..RATE as usize).map(|i| if (i / 50) % 2 == 0 { 1.0 } else { -1.0 }).collect();
        let out = run(TapeMode::Distorted, &square);
        assert!(out.iter().all(|v| v.is_finite() && v.abs() < 1.6));
    }
}
