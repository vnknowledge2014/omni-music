#![allow(dead_code)]

//! Pure-Rust biquad filter for 10-band parametric EQ.
//!
//! Each filter instance holds its own delay-line state, so you need one
//! instance per channel per band (stereo × 10 bands = 20 instances).

use std::f64::consts::PI;

/// Second-order IIR (biquad) filter.
#[derive(Clone)]
pub struct BiquadFilter {
    // Transfer-function coefficients (normalised so a0 = 1).
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    // Delay-line state.
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl BiquadFilter {
    /// Identity (pass-through) filter.
    pub fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    /// Configure as a **peaking EQ** filter.
    ///
    /// * `freq`       – centre frequency in Hz
    /// * `q`          – quality factor (1.41 for octave-spaced 10-band EQ)
    /// * `gain_db`    – boost / cut in dB
    /// * `sample_rate` – output sample rate in Hz
    pub fn set_peaking(&mut self, freq: f64, q: f64, gain_db: f64, sample_rate: f64) {
        if gain_db.abs() < 0.001 {
            *self = Self::identity();
            return;
        }
        let a = 10f64.powf(gain_db / 40.0); // amplitude
        let w0 = 2.0 * PI * freq / sample_rate;
        let alpha = w0.sin() / (2.0 * q);

        let a0 = 1.0 + alpha / a;
        self.b0 = (1.0 + alpha * a) / a0;
        self.b1 = (-2.0 * w0.cos()) / a0;
        self.b2 = (1.0 - alpha * a) / a0;
        self.a1 = (-2.0 * w0.cos()) / a0;
        self.a2 = (1.0 - alpha / a) / a0;
    }

    /// Configure as a **low-shelf** filter (slope S = 1).
    pub fn set_low_shelf(&mut self, freq: f64, gain_db: f64, sample_rate: f64) {
        if gain_db.abs() < 0.001 {
            *self = Self::identity();
            return;
        }
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * sin_w0 / 2.0 * 2.0f64.sqrt();

        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        self.b0 = (a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha)) / a0;
        self.b1 = (2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0)) / a0;
        self.b2 = (a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha)) / a0;
        self.a1 = (-2.0 * ((a - 1.0) + (a + 1.0) * cos_w0)) / a0;
        self.a2 = ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha) / a0;
    }

    /// Configure as a **high-shelf** filter (slope S = 1).
    pub fn set_high_shelf(&mut self, freq: f64, gain_db: f64, sample_rate: f64) {
        if gain_db.abs() < 0.001 {
            *self = Self::identity();
            return;
        }
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * sin_w0 / 2.0 * 2.0f64.sqrt();

        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        self.b0 = (a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha)) / a0;
        self.b1 = (-2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0)) / a0;
        self.b2 = (a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha)) / a0;
        self.a1 = (2.0 * ((a - 1.0) - (a + 1.0) * cos_w0)) / a0;
        self.a2 = ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha) / a0;
    }

    /// Process a single sample through the filter (Direct Form II).
    #[inline(always)]
    pub fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// Centre frequencies for the standard 10-band EQ.
pub const EQ_FREQUENCIES: [f64; 10] = [
    32.0, 64.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

/// A complete 10-band EQ chain for one audio channel.
pub struct EqChain {
    bands: [BiquadFilter; 10],
}

impl EqChain {
    pub fn new() -> Self {
        Self {
            bands: std::array::from_fn(|_| BiquadFilter::identity()),
        }
    }

    /// Recalculate all filter coefficients from the given gain array.
    pub fn update(&mut self, gains_db: &[f32; 10], sample_rate: f64) {
        for (i, freq) in EQ_FREQUENCIES.iter().enumerate() {
            let gain = gains_db[i] as f64;
            if *freq <= 64.0 {
                self.bands[i].set_low_shelf(*freq, gain, sample_rate);
            } else if *freq >= 8000.0 {
                self.bands[i].set_high_shelf(*freq, gain, sample_rate);
            } else {
                self.bands[i].set_peaking(*freq, 1.41, gain, sample_rate);
            }
        }
    }

    /// Process a single sample through all 10 bands.
    #[inline(always)]
    pub fn process(&mut self, sample: f64) -> f64 {
        let mut s = sample;
        for band in &mut self.bands {
            s = band.process(s);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_RATE: f64 = 44100.0;

    // ── BiquadFilter ──────────────────────────────────────────────────

    #[test]
    fn test_identity_coefficients() {
        let f = BiquadFilter::identity();
        assert_eq!(f.b0, 1.0);
        assert_eq!(f.b1, 0.0);
        assert_eq!(f.b2, 0.0);
        assert_eq!(f.a1, 0.0);
        assert_eq!(f.a2, 0.0);
    }

    #[test]
    fn test_identity_passthrough() {
        let mut f = BiquadFilter::identity();
        let samples = [0.5, -0.3, 1.0, 0.0, -1.0];
        for &s in &samples {
            let out = f.process(s);
            assert!(
                (out - s).abs() < 1e-10,
                "identity filter should pass through, got {} for input {}",
                out,
                s
            );
        }
    }

    #[test]
    fn test_peaking_zero_gain_is_identity() {
        let mut f = BiquadFilter::identity();
        f.set_peaking(1000.0, 1.41, 0.0, SAMPLE_RATE);
        assert_eq!(f.b0, 1.0, "zero gain peaking should reset to identity");
        assert_eq!(f.b1, 0.0);
        assert_eq!(f.b2, 0.0);
    }

    #[test]
    fn test_peaking_near_zero_gain_is_identity() {
        let mut f = BiquadFilter::identity();
        f.set_peaking(1000.0, 1.41, 0.0005, SAMPLE_RATE);
        assert_eq!(f.b0, 1.0, "near-zero gain peaking should reset to identity");
    }

    #[test]
    fn test_peaking_boost_changes_coefficients() {
        let mut f = BiquadFilter::identity();
        f.set_peaking(1000.0, 1.41, 6.0, SAMPLE_RATE);
        assert_ne!(f.b0, 1.0, "6dB boost should change b0 from identity");
    }

    #[test]
    fn test_peaking_boost_amplifies_signal() {
        // Generate a 1kHz sine wave and check that +12dB peaking makes it louder
        let mut boosted = BiquadFilter::identity();
        boosted.set_peaking(1000.0, 1.41, 12.0, SAMPLE_RATE);

        let mut identity = BiquadFilter::identity();

        let freq = 1000.0;
        let mut energy_boosted = 0.0;
        let mut energy_identity = 0.0;
        let num_samples = 4410; // 0.1 seconds

        for i in 0..num_samples {
            let t = i as f64 / SAMPLE_RATE;
            let sample = (2.0 * std::f64::consts::PI * freq * t).sin();
            let out_b = boosted.process(sample);
            let out_i = identity.process(sample);
            energy_boosted += out_b * out_b;
            energy_identity += out_i * out_i;
        }

        assert!(
            energy_boosted > energy_identity,
            "12dB boost at 1kHz should amplify a 1kHz signal"
        );
    }

    #[test]
    fn test_peaking_cut_attenuates_signal() {
        let mut cut = BiquadFilter::identity();
        cut.set_peaking(1000.0, 1.41, -12.0, SAMPLE_RATE);

        let freq = 1000.0;
        let mut energy_cut = 0.0;
        let mut energy_ref = 0.0;
        let num_samples = 4410;

        for i in 0..num_samples {
            let t = i as f64 / SAMPLE_RATE;
            let sample = (2.0 * std::f64::consts::PI * freq * t).sin();
            let out = cut.process(sample);
            energy_cut += out * out;
            energy_ref += sample * sample;
        }

        assert!(
            energy_cut < energy_ref,
            "12dB cut at 1kHz should attenuate a 1kHz signal"
        );
    }

    #[test]
    fn test_low_shelf_zero_gain_identity() {
        let mut f = BiquadFilter::identity();
        f.set_low_shelf(64.0, 0.0, SAMPLE_RATE);
        assert_eq!(f.b0, 1.0, "zero gain low shelf should be identity");
    }

    #[test]
    fn test_high_shelf_zero_gain_identity() {
        let mut f = BiquadFilter::identity();
        f.set_high_shelf(8000.0, 0.0, SAMPLE_RATE);
        assert_eq!(f.b0, 1.0, "zero gain high shelf should be identity");
    }

    #[test]
    fn test_process_maintains_stability() {
        let mut f = BiquadFilter::identity();
        f.set_peaking(2000.0, 1.41, 12.0, SAMPLE_RATE);

        for i in 0..100_000 {
            let sample = ((i as f64 / SAMPLE_RATE) * 2.0 * std::f64::consts::PI * 440.0).sin();
            let out = f.process(sample);
            assert!(
                out.is_finite(),
                "output should never be NaN/Inf at sample {}",
                i
            );
        }
    }

    // ── EQ_FREQUENCIES ────────────────────────────────────────────────

    #[test]
    fn test_eq_frequencies_count() {
        assert_eq!(EQ_FREQUENCIES.len(), 10, "should have 10 EQ bands");
    }

    #[test]
    fn test_eq_frequencies_ascending() {
        for i in 1..EQ_FREQUENCIES.len() {
            assert!(
                EQ_FREQUENCIES[i] > EQ_FREQUENCIES[i - 1],
                "frequencies should be ascending: {} <= {}",
                EQ_FREQUENCIES[i],
                EQ_FREQUENCIES[i - 1]
            );
        }
    }

    #[test]
    fn test_eq_frequencies_valid_range() {
        // Read through a slice so the check is a real runtime assertion rather
        // than a constant the compiler folds away.
        let freqs: &[f64] = &EQ_FREQUENCIES;
        assert!(freqs[0] >= 20.0, "lowest band should be >= 20 Hz");
        assert!(
            freqs[freqs.len() - 1] <= 20000.0,
            "highest band should be <= 20 kHz"
        );
    }

    // ── EqChain ───────────────────────────────────────────────────────

    #[test]
    fn test_eq_chain_new_is_passthrough() {
        let mut chain = EqChain::new();
        let samples = [0.5, -0.3, 1.0, 0.0, -1.0];
        for &s in &samples {
            let out = chain.process(s);
            assert!(
                (out - s).abs() < 1e-10,
                "new EqChain should be passthrough, got {} for input {}",
                out,
                s
            );
        }
    }

    #[test]
    fn test_eq_chain_flat_update_passthrough() {
        let mut chain = EqChain::new();
        let gains = [0.0f32; 10];
        chain.update(&gains, SAMPLE_RATE);

        // After updating with all-zero gains, should still be passthrough
        let mut input_energy = 0.0;
        let mut output_energy = 0.0;
        for i in 0..4410 {
            let t = i as f64 / SAMPLE_RATE;
            let sample = (2.0 * std::f64::consts::PI * 440.0 * t).sin();
            let out = chain.process(sample);
            input_energy += sample * sample;
            output_energy += out * out;
        }
        let ratio = output_energy / input_energy;
        assert!(
            (ratio - 1.0).abs() < 0.01,
            "flat EQ should be ~unity gain, ratio was {}",
            ratio
        );
    }

    #[test]
    fn test_eq_chain_nonzero_gains_change_output() {
        let mut chain = EqChain::new();
        let mut gains = [0.0f32; 10];
        gains[4] = 12.0; // +12dB at 500Hz

        chain.update(&gains, SAMPLE_RATE);

        // Process a broadband signal
        let mut identity_energy = 0.0;
        let mut eq_energy = 0.0;
        let mut flat_chain = EqChain::new();
        flat_chain.update(&[0.0f32; 10], SAMPLE_RATE);

        for i in 0..44100 {
            let t = i as f64 / SAMPLE_RATE;
            let sample = (2.0 * std::f64::consts::PI * 500.0 * t).sin();
            let out_eq = chain.process(sample);
            let out_flat = flat_chain.process(sample);
            eq_energy += out_eq * out_eq;
            identity_energy += out_flat * out_flat;
        }

        assert!(
            eq_energy > identity_energy * 1.5,
            "12dB boost at 500Hz should significantly increase energy of a 500Hz tone"
        );
    }

    #[test]
    fn test_eq_chain_process_no_nan() {
        let mut chain = EqChain::new();
        let mut gains = [0.0f32; 10];
        for (i, g) in gains.iter_mut().enumerate() {
            *g = if i % 2 == 0 { 6.0 } else { -6.0 };
        }
        chain.update(&gains, SAMPLE_RATE);

        for i in 0..100_000 {
            let t = i as f64 / SAMPLE_RATE;
            let sample = (2.0 * std::f64::consts::PI * 440.0 * t).sin();
            let out = chain.process(sample);
            assert!(
                out.is_finite(),
                "EQ chain output should never be NaN/Inf at sample {}",
                i
            );
        }
    }
}
