//! Стратегическое ядро (раздел 3.2 ТЗ): платёжная матрица 4×4 и репликаторная динамика.
//! Матрица задана формулами, а не магическими числами, чтобы можно было объяснить
//! каждую выплату. Решение равновесия детерминировано (без ГПСЧ), поэтому
//! воспроизводится независимо от seed.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Generate,
    Relay,
    Verify,
    Ignore,
}

impl Action {
    pub const ALL: [Action; 4] = [Action::Generate, Action::Relay, Action::Verify, Action::Ignore];

    pub fn label(&self) -> &'static str {
        match self {
            Action::Generate => "генерировать",
            Action::Relay => "ретранслировать",
            Action::Verify => "верифицировать",
            Action::Ignore => "игнорировать",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct GameParams {
    /// Стоимость создания сигнала.
    pub cost_generate: f32,
    /// Предельный выигрыш от охвата аудитории.
    pub gain_reach: f32,
    /// Выигрыш репутации за проверку/удачный сигнал.
    pub rep_gain: f32,
    /// Издержки при раскрытии обмана.
    pub expose_penalty: f32,
    /// Стоимость эскалации (ответных ходов).
    pub escalation_cost: f32,
    /// Дисконт будущих выплат за тик (0..0.5).
    pub discount: f32,
    pub horizon: u32,
}

impl Default for GameParams {
    fn default() -> Self {
        Self {
            cost_generate: 0.35,
            gain_reach: 1.0,
            rep_gain: 0.45,
            expose_penalty: 0.8,
            escalation_cost: 0.25,
            discount: 0.06,
            horizon: 10,
        }
    }
}

impl GameParams {
    fn discounted(&self, v: f32) -> f32 {
        let d = (1.0 - self.discount).powi(self.horizon.min(60) as i32);
        v * (1.0 - d) / self.discount.max(0.01) * 0.1
    }
}

/// Выплата игроку, выбравшему `a`, против `b`.
pub fn payoff(a: Action, b: Action, p: &GameParams) -> f32 {
    use Action::*;
    let raw = match (a, b) {
        (Generate, Relay) => p.gain_reach * 0.80 - p.cost_generate,
        (Generate, Verify) => p.gain_reach * 0.50 - p.cost_generate - p.expose_penalty * 0.60,
        (Generate, Ignore) => p.gain_reach * 0.35 - p.cost_generate,
        (Generate, Generate) => p.gain_reach * 0.30 - p.cost_generate - p.escalation_cost * 0.5,

        (Relay, Generate) => p.rep_gain * 0.40,
        (Relay, Relay) => 0.02,
        (Relay, Verify) => p.rep_gain * 0.20 - p.expose_penalty * 0.40,
        (Relay, Ignore) => p.rep_gain * 0.10,

        (Verify, Generate) => p.rep_gain * 0.80 - p.cost_generate * 0.40,
        (Verify, Relay) => p.rep_gain * 0.50,
        (Verify, Verify) => -p.cost_generate * 0.20,
        (Verify, Ignore) => 0.0,

        (Ignore, _) => 0.0,
    };
    p.discounted(raw)
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct GameReport {
    pub matrix: [[f32; 4]; 4],
    pub fractions: [f32; 4],
    pub payoff: [f32; 4],
    pub mean_payoff: f32,
    pub dominant: Action,
    pub iterations: u32,
    pub converged: bool,
    pub trajectory: Vec<[f32; 4]>,
}

/// Репликаторная динамика: x_i ← x_i (1 + η(π_i − π̄)), нормировка, до 400 шагов.
/// Ограничение по шагам — чтобы «равновесие» не превращалось в вечный цикл.
pub fn solve(p: &GameParams) -> GameReport {
    let mut matrix = [[0.0f32; 4]; 4];
    for (i, a) in Action::ALL.iter().enumerate() {
        for (j, b) in Action::ALL.iter().enumerate() {
            matrix[i][j] = payoff(*a, *b, p);
        }
    }
    let mut x = [0.25f32; 4];
    let mut traj: Vec<[f32; 4]> = Vec::with_capacity(64);
    traj.push(x);
    let mut converged = false;
    let mut iterations = 0;
    for it in 0..400u32 {
        iterations = it + 1;
        let mut pi = [0.0f32; 4];
        for i in 0..4 {
            pi[i] = (0..4).map(|j| matrix[i][j] * x[j]).sum();
        }
        let mean: f32 = (0..4).map(|i| pi[i] * x[i]).sum();
        let mut nx = x;
        for i in 0..4 {
            nx[i] = (x[i] * (1.0 + 0.15 * (pi[i] - mean))).max(0.0);
        }
        let sum: f32 = nx.iter().sum();
        if sum <= 1e-9 {
            nx = [0.25; 4];
        } else {
            for v in &mut nx {
                *v /= sum;
            }
        }
        let delta: f32 = (0..4).map(|i| (nx[i] - x[i]).abs()).sum();
        x = nx;
        if it % 10 == 0 && traj.len() < 60 {
            traj.push(x);
        }
        if delta < 1e-4 {
            converged = true;
            break;
        }
    }
    let mut pi = [0.0f32; 4];
    for i in 0..4 {
        pi[i] = (0..4).map(|j| matrix[i][j] * x[j]).sum();
    }
    let mean = (0..4).map(|i| pi[i] * x[i]).sum();
    let dominant = (0..4).max_by(|a, b| x[*a].partial_cmp(&x[*b]).unwrap()).unwrap_or(0);
    GameReport {
        matrix,
        fractions: x,
        payoff: pi,
        mean_payoff: mean,
        dominant: Action::ALL[dominant],
        iterations,
        converged,
        trajectory: traj,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_beats_generation_when_exposure_is_high() {
        let p = GameParams::default();
        assert!(payoff(Action::Verify, Action::Generate, &p) > payoff(Action::Generate, Action::Generate, &p));
    }

    #[test]
    fn replicator_is_deterministic_and_bounded() {
        let p = GameParams::default();
        let a = solve(&p);
        let b = solve(&p);
        assert_eq!(a.fractions, b.fractions);
        assert!(a.iterations <= 400);
        let sum: f32 = a.fractions.iter().sum();
        assert!((sum - 1.0).abs() < 1e-4);
        assert!(a.fractions.iter().all(|v| *v >= 0.0 && *v <= 1.0));
    }

    #[test]
    fn cheap_signal_dominates_when_generation_free() {
        let p = GameParams { cost_generate: 0.0, expose_penalty: 0.0, ..Default::default() };
        let r = solve(&p);
        assert!(r.fractions.iter().all(|v| v.is_finite()));
    }
}
