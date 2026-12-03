//! Детерминированный PRNG: xoshiro256** + splitmix64 для инициализации.
//! Требование ТЗ: при заданном seed и идентичных входах прогон воспроизводим бит-в-бит,
//! включая состояние ГПСЧ на каждом тике (состояние попадает в снапшот для отката).

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Rng {
    s: [u64; 4],
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        let mut x = seed;
        let mut next = || {
            x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = x;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        Rng { s: [next(), next(), next(), next()] }
    }

    /// Прямая установка состояния — нужна для точного отката сценария.
    pub fn from_state(s: [u64; 4]) -> Self {
        let mut r = Rng { s };
        // состояние не должно быть нулевым
        if r.s == [0; 4] {
            r.s[0] = 0x9E37_79B9_7F4A_7C15;
        }
        r
    }

    pub fn state(&self) -> [u64; 4] {
        self.s
    }

    pub fn next_u64(&mut self) -> u64 {
        let result = self.s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        result
    }

    /// Равномерное [0,1).
    pub fn f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u64 << 24) as f32)
    }

    /// Равномерное целое [lo, hi) без паники на пустом диапазоне.
    pub fn range(&mut self, lo: usize, hi: usize) -> usize {
        if hi <= lo {
            return lo;
        }
        lo + (self.next_u64() % ((hi - lo) as u64)) as usize
    }

    pub fn chance(&mut self, p: f32) -> bool {
        self.f32() < p.clamp(0.0, 1.0)
    }

    /// Приблизительно нормальное (сумма 4 равномерных), среднее 0, сигма ~0.58.
    pub fn gauss(&mut self) -> f32 {
        (self.f32() + self.f32() + self.f32() + self.f32() - 2.0) * 1.73
    }

    pub fn unit(&mut self) -> (f32, f32) {
        let a = self.f32() * std::f32::consts::TAU;
        (a.cos(), a.sin())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_stream() {
        let mut a = Rng::new(42);
        let mut b = Rng::new(42);
        for _ in 0..1000 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }

    #[test]
    fn restore_state_reproduces_tail() {
        let mut a = Rng::new(7);
        for _ in 0..37 {
            a.next_u64();
        }
        let snap = a.state();
        let mut b = Rng::from_state(snap);
        for _ in 0..50 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }

    #[test]
    fn range_is_bounded() {
        let mut r = Rng::new(1);
        for _ in 0..10_000 {
            let v = r.range(5, 9);
            assert!((5..9).contains(&v));
        }
    }
}
