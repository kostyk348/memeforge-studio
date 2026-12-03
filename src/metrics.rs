//! Метрики динамики (раздел 2.2 ТЗ) — чистые функции, тестируемые без симуляции.
//!
//! Формулы зафиксированы явно, потому что «фазовая когерентность» и «семантический дрейф»
//! в ТЗ названы, но не определены. Здесь — рабочее определение каждого числа:
//!   R_m  — передачи за окно / (носители × длина окна), т.е. акты на носителя за тик;
//!   μ_m  — средняя semantic_distance предок→потомок по мутациям окна;
//!   C_φ  — параметр порядка Курамото |Σ e^{iφ}|/N по активным носителям (0..1);
//!   Δ_s  — 1 − косинус между распределением связей концепта сейчас и в базисе;
//!   H_c  — нормированная энтропия распределения семейств в активных носителях.

/// Параметр порядка Курамото. Вход: (фаза, вес) на каждый активный узел.
pub fn order_parameter(nodes: &[(f32, f32)]) -> f32 {
    let total: f32 = nodes.iter().map(|(_, w)| *w).sum();
    if total <= 1e-6 {
        return 0.0;
    }
    let (mut sx, mut sy) = (0.0f32, 0.0f32);
    for (phase, w) in nodes {
        sx += phase.cos() * w;
        sy += phase.sin() * w;
    }
    ((sx * sx + sy * sy).sqrt() / total).clamp(0.0, 1.0)
}

/// Энтропия Шеннона в битах, нормированная на ln(k); 0 при одном классе.
pub fn normalized_entropy(counts: &[usize]) -> f32 {
    let total: usize = counts.iter().sum();
    if total == 0 {
        return 0.0;
    }
    let k = counts.iter().filter(|c| **c > 0).count();
    if k <= 1 {
        return 0.0;
    }
    let mut h = 0.0f32;
    for c in counts.iter().filter(|c| **c > 0) {
        let p = *c as f32 / total as f32;
        h -= p * p.ln();
    }
    (h / (k as f32).ln()).clamp(0.0, 1.0)
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let mut dot = 0.0;
    let mut na = 0.0;
    let mut nb = 0.0;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na <= 1e-9 || nb <= 1e-9 {
        return 0.0;
    }
    (dot / (na.sqrt() * nb.sqrt())).clamp(-1.0, 1.0)
}

/// Семантический дрейф: 1 − косинус распределений связей.
pub fn drift(a: &[f32], b: &[f32]) -> f32 {
    (1.0 - cosine(a, b)).clamp(0.0, 1.0)
}

/// Нормирует счётчики в распределение; пустой вектор → нули.
pub fn normalize(counts: &[u32]) -> Vec<f32> {
    let total: u32 = counts.iter().sum();
    if total == 0 {
        return vec![0.0; counts.len()];
    }
    counts.iter().map(|c| *c as f32 / total as f32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_parameter_extremes() {
        let in_phase: Vec<(f32, f32)> = (0..20).map(|_| (0.7f32, 1.0)).collect();
        assert!((order_parameter(&in_phase) - 1.0).abs() < 1e-4);
        let spread: Vec<(f32, f32)> =
            (0..8).map(|i| (i as f32 * std::f32::consts::TAU / 8.0, 1.0)).collect();
        assert!(order_parameter(&spread) < 0.05);
        assert_eq!(order_parameter(&[]), 0.0);
    }

    #[test]
    fn entropy_edges() {
        assert_eq!(normalized_entropy(&[10, 0, 0]), 0.0);
        assert!((normalized_entropy(&[5, 5]) - 1.0).abs() < 1e-4);
        assert!(normalized_entropy(&[8, 1, 1]) < 1.0);
    }

    #[test]
    fn drift_is_zero_for_same_distribution() {
        let a = normalize(&[3, 1, 2, 0]);
        assert!(drift(&a, &a) < 1e-5);
        let b = normalize(&[0, 0, 1, 9]);
        assert!(drift(&a, &b) > 0.3);
    }
}
