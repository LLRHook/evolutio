//! Deterministic PRNG, bit-exact pure-f32 math, and checksum helpers.
//!
//! Avoids platform-dependent libm transcendentals so native and wasm32 agree bit for bit.

pub const PI: f32 = core::f32::consts::PI;
pub const TAU: f32 = core::f32::consts::TAU;
pub const FRAC_PI_2: f32 = core::f32::consts::FRAC_PI_2;
pub const FRAC_PI_4: f32 = core::f32::consts::FRAC_PI_4;

/// Deterministic Xoshiro256++ PRNG seeded via SplitMix64.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rng {
    s: [u64; 4],
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        let mut z = seed;
        let mut splitmix = || {
            z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut x = z;
            x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            x ^ (x >> 31)
        };
        let mut s = [splitmix(), splitmix(), splitmix(), splitmix()];
        if s == [0; 4] {
            s[0] = 1;
        }
        Self { s }
    }

    pub fn from_state(mut s: [u64; 4]) -> Self {
        if s == [0; 4] {
            s[0] = 1;
        }
        Self { s }
    }

    pub fn state(&self) -> [u64; 4] {
        self.s
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let result = self.s[0]
            .wrapping_add(self.s[3])
            .rotate_left(23)
            .wrapping_add(self.s[0]);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        result
    }

    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    /// Uniform float in [0.0, 1.0).
    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) * (1.0 / 16_777_216.0)
    }

    /// Uniform float in [-1.0, 1.0).
    #[inline]
    pub fn signed_f32(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }

    #[inline]
    pub fn range_f32(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }

    /// Approximate unit-variance Gaussian using Irwin-Hall(6); deterministic and transcendental-free.
    #[inline]
    pub fn normal_f32(&mut self) -> f32 {
        let sum = self.next_f32()
            + self.next_f32()
            + self.next_f32()
            + self.next_f32()
            + self.next_f32()
            + self.next_f32();
        (sum - 3.0) * core::f32::consts::SQRT_2
    }

    #[inline]
    pub fn chance(&mut self, p: f32) -> bool {
        p > 0.0 && (p >= 1.0 || self.next_f32() < p)
    }

    #[inline]
    pub fn usize_below(&mut self, n: usize) -> usize {
        if n <= 1 {
            0
        } else {
            (self.next_u64() % (n as u64)) as usize
        }
    }
}

/// Sanitize an untrusted float, falling back if NaN/infinite, then clamping.
#[inline]
pub fn sanitize_f32(v: f32, fallback: f32, lo: f32, hi: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback.clamp(lo, hi)
    }
}

/// Wrap angle into (-PI, PI] using pure IEEE-754 f32 operations.
#[inline]
pub fn wrap_angle(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let inv_tau = 1.0 / TAU;
    let k = (x * inv_tau + 0.5).floor();
    let r = x - k * TAU;
    if r > PI {
        r - TAU
    } else if r <= -PI {
        r + TAU
    } else {
        r
    }
}

/// Bit-exact pure-f32 `(sin(x), cos(x))` using range reduction and minimax polynomials.
#[inline]
pub fn sincos_f32(x: f32) -> (f32, f32) {
    let r = wrap_angle(x);
    let (u, cos_sign) = if r > FRAC_PI_2 {
        (PI - r, -1.0_f32)
    } else if r < -FRAC_PI_2 {
        (-PI - r, -1.0_f32)
    } else {
        (r, 1.0_f32)
    };
    let u2 = u * u;
    let s = u
        * (1.0
            + u2 * (-0.166_666_57
                + u2 * (0.008_333_026 + u2 * (-0.000_198_074_18 + u2 * 0.000_002_601_903))));
    let c = cos_sign
        * (1.0
            + u2 * (-0.5
                + u2 * (0.041_666_668
                    + u2 * (-0.001_388_888_9
                        + u2 * (0.000_024_801_587 - 0.000_000_275_573_2 * u2)))));
    (s.clamp(-1.0, 1.0), c.clamp(-1.0, 1.0))
}

#[inline]
pub fn sin_f32(x: f32) -> f32 {
    sincos_f32(x).0
}

#[inline]
pub fn cos_f32(x: f32) -> f32 {
    sincos_f32(x).1
}

/// Bit-exact pure-f32 `atan2(y, x)` accurate to ~1.5e-5 rad.
#[inline]
pub fn atan2_f32(y: f32, x: f32) -> f32 {
    if !x.is_finite() || !y.is_finite() || (x == 0.0 && y == 0.0) {
        return 0.0;
    }
    let ax = x.abs();
    let ay = y.abs();
    let swap = ay > ax;
    let z = if swap { ax / ay } else { ay / ax };
    let z2 = z * z;
    let mut r = z
        * (0.999_977_26
            + z2 * (-0.332_623_47
                + z2 * (0.193_543_46
                    + z2 * (-0.116_432_87 + z2 * (0.052_653_32 - 0.011_721_2 * z2)))));
    if swap {
        r = FRAC_PI_2 - r;
    }
    if x < 0.0 {
        r = PI - r;
    }
    if y < 0.0 { -r } else { r }
}

/// Smooth, strictly monotonic Padé approximation of `tanh(x)`; bit-exact everywhere.
#[inline]
pub fn tanh_f32(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    if x <= -3.0 {
        -1.0
    } else if x >= 3.0 {
        1.0
    } else {
        let x2 = x * x;
        (x * (27.0 + x2) / (27.0 + 9.0 * x2)).clamp(-1.0, 1.0)
    }
}

/// Standard IEEE CRC-32 checksum.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trig_matches_std() {
        for i in -200..=200 {
            let x = (i as f32) * 0.07;
            let (s, c) = sincos_f32(x);
            assert!((s - x.sin()).abs() < 2e-5, "sin({x}): {s} vs {}", x.sin());
            assert!((c - x.cos()).abs() < 2e-5, "cos({x}): {c} vs {}", x.cos());
        }
        for ix in -10..=10 {
            for iy in -10..=10 {
                if ix == 0 && iy == 0 {
                    continue;
                }
                let x = ix as f32 * 0.37;
                let y = iy as f32 * 0.51;
                let a = atan2_f32(y, x);
                let std_a = y.atan2(x);
                assert!(
                    (wrap_angle(a - std_a)).abs() < 5e-4,
                    "atan2({y},{x}): {a} vs {std_a}"
                );
            }
        }
    }

    #[test]
    fn tanh_monotonic_and_bounded() {
        let mut prev = -1.0_f32;
        for i in -400..=400 {
            let x = i as f32 * 0.01;
            let t = tanh_f32(x);
            assert!((-1.0..=1.0).contains(&t));
            assert!(t >= prev - 1e-7);
            prev = t;
        }
        assert_eq!(tanh_f32(f32::NAN), 0.0);
    }

    #[test]
    fn rng_repeatable() {
        let mut a = Rng::new(42);
        let mut b = Rng::new(42);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }
}
