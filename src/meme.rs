//! MemeUnit и операторы трансформации. Ни одного заранее заданного текста:
//! лексика операторов (аспекты, сущности) приходит из корпуса через `Lexicon`.
//!
//! Мутация меняет СТРУКТУРУ (пропозиции, сущности, аспекты), а не создаёт
//! убедительный контент для реальной аудитории. Это модель распространения,
//! не генератор пропаганды.

use serde::{Deserialize, Serialize};

use crate::capsule::hash_u64;
use crate::corpus::{normalize_word, raw_words};
use crate::rng::Rng;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MemeUnit {
    pub id: String,
    pub lineage_ids: Vec<String>,
    pub generation: u32,
    pub family: String,
    /// [семантика, носитель, эмоция, структура, фаза]
    pub mutation_vector: [f32; 5],
    pub propositions: Vec<String>,
    pub entities: Vec<String>,
    pub aspects: Vec<String>,
    pub presuppositions: Vec<String>,
    pub modality: String,
    pub length: u32,
    pub packaging: f32,
    pub emotional: f32,
    pub in_group: f32,
    pub simplicity: f32,
    pub paradox: f32,
    pub narrative_open: f32,
    pub camouflage: f32,
    pub phase: f32,
    pub ttl: u32,
    pub decay: f32,
    pub drift_from_root: f32,
    pub template: f32,
    pub source_span: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Reframe,
    Chain,
    Fragment,
    Syntax,
    Contamination,
}

impl Operator {
    pub const ALL: [Operator; 5] = [
        Operator::Reframe,
        Operator::Chain,
        Operator::Fragment,
        Operator::Syntax,
        Operator::Contamination,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Operator::Reframe => "reframe",
            Operator::Chain => "chain",
            Operator::Fragment => "fragment",
            Operator::Syntax => "syntax",
            Operator::Contamination => "contamination",
        }
    }
}

/// Лексика, выведенная из корпуса для конкретной темы.
#[derive(Clone, Debug, Default)]
pub struct Lexicon {
    pub aspects: Vec<String>,
    pub entities: Vec<String>,
}

impl Lexicon {
    pub fn aspect(&self, rng: &mut Rng) -> Option<&String> {
        if self.aspects.is_empty() {
            None
        } else {
            Some(&self.aspects[rng.range(0, self.aspects.len())])
        }
    }

    pub fn entity(&self, rng: &mut Rng) -> Option<&String> {
        if self.entities.is_empty() {
            None
        } else {
            Some(&self.entities[rng.range(0, self.entities.len())])
        }
    }
}

impl MemeUnit {
    pub fn from_claim(
        id: &str,
        family: &str,
        propositions: Vec<String>,
        entities: Vec<String>,
        aspects: Vec<String>,
        emotional: f32,
        template: f32,
        phase: f32,
        source_span: &str,
    ) -> Self {
        let text = propositions.join(" ");
        MemeUnit {
            id: id.to_string(),
            lineage_ids: vec![],
            generation: 0,
            mutation_vector: [0.0; 5],
            family: family.to_string(),
            propositions,
            entities,
            aspects,
            presuppositions: vec![],
            modality: "text".into(),
            length: text.chars().count() as u32,
            packaging: 0.5,
            emotional: emotional.clamp(0.0, 1.0),
            in_group: 0.0,
            simplicity: (1.0 - template).clamp(0.0, 1.0) * 0.6,
            paradox: 0.0,
            narrative_open: 0.0,
            camouflage: 0.0,
            phase,
            ttl: 10_000,
            decay: 0.02,
            drift_from_root: 0.0,
            template,
            source_span: source_span.to_string(),
        }
    }

    pub fn text(&self) -> String {
        self.propositions.join(" ")
    }

    pub fn short_id(&self) -> String {
        self.id.chars().rev().take(8).collect::<String>().chars().rev().collect()
    }

    pub fn fitness(&self) -> f32 {
        (0.30 * self.emotional
            + 0.18 * self.in_group
            + 0.22 * self.simplicity
            + 0.15 * self.paradox
            + 0.15 * self.narrative_open)
            .clamp(0.02, 1.0)
    }

    pub fn tokens(&self) -> Vec<String> {
        raw_words(&self.text())
            .into_iter()
            .filter(|w| w.chars().count() >= 2)
            .collect()
    }

    pub fn mutate(&self, op: Operator, rng: &mut Rng, lex: &Lexicon, generation_bump: u32) -> Vec<MemeUnit> {
        let mut base = self.clone();
        base.lineage_ids = vec![self.id.clone()];
        base.generation = self.generation + generation_bump;
        base.template = (self.template * 0.98).clamp(0.0, 1.0);
        let mut children = Vec::new();

        match op {
            Operator::Reframe => {
                if let Some(a) = lex.aspect(rng) {
                    base.aspects.push(a.clone());
                    if let Some(first) = base.propositions.first_mut() {
                        *first = format!("{} — {}", a, first);
                    }
                }
                base.emotional = (base.emotional + 0.12).min(1.0);
                base.paradox = (base.paradox + 0.05).min(1.0);
                base.mutation_vector = [0.25, 0.05, 0.12, 0.05, 0.03];
                children.push(base);
            }
            Operator::Chain => {
                let keep = (base.propositions.len() * 3 / 4).max(1);
                base.propositions.truncate(keep);
                base.simplicity = (base.simplicity + 0.08).min(1.0);
                base.mutation_vector = [0.35, 0.10, 0.0, 0.15, 0.02];
                children.push(base);
            }
            Operator::Fragment => {
                if base.propositions.len() >= 2 {
                    let half = base.propositions.len() / 2;
                    let mut a = base.clone();
                    a.propositions = base.propositions[..half].to_vec();
                    a.presuppositions.push("1/2".into());
                    a.mutation_vector = [0.18, 0.30, 0.0, 0.20, 0.10];
                    let mut b = base;
                    b.propositions = b.propositions[half..].to_vec();
                    b.presuppositions.push("2/2".into());
                    b.mutation_vector = [0.18, 0.30, 0.0, 0.20, 0.10];
                    children.push(a);
                    children.push(b);
                } else {
                    base.presuppositions.push("1/2".into());
                    base.mutation_vector = [0.15, 0.25, 0.0, 0.15, 0.08];
                    children.push(base);
                }
            }
            Operator::Syntax => {
                let compress = rng.chance(0.5);
                if compress {
                    base.propositions = base
                        .propositions
                        .iter()
                        .map(|p| {
                            let cut = p.find(|c| c == ',' || c == ';' || c == '：' || c == '，').unwrap_or(p.len());
                            p[..cut].trim().to_string()
                        })
                        .collect();
                    base.packaging = (base.packaging + 0.1).min(1.0);
                } else if let Some(a) = lex.aspect(rng) {
                    base.propositions.push(a.clone());
                    base.packaging = (base.packaging - 0.1).max(0.0);
                }
                base.mutation_vector = [0.10, 0.28, 0.0, 0.30, 0.02];
                children.push(base);
            }
            Operator::Contamination => {
                if let Some(e) = lex.entity(rng) {
                    if !base.entities.iter().any(|x| x.eq_ignore_ascii_case(e)) {
                        base.entities.push(e.clone());
                        if let Some(first) = base.propositions.first_mut() {
                            *first = format!("{} ↔ {}", first, e);
                        }
                    }
                }
                base.paradox = (base.paradox + 0.1).min(1.0);
                base.mutation_vector = [0.42, 0.02, 0.05, 0.05, 0.0];
                children.push(base);
            }
        }

        let parent_drift = self.drift_from_root;
        let parent_tokens = self.tokens();
        for c in &mut children {
            c.length = c.text().chars().count() as u32;
            let child_tokens = c.tokens();
            let mu = jaccard_distance(&parent_tokens, &child_tokens);
            c.drift_from_root = (parent_drift + mu * (1.0 - parent_drift * 0.5)).min(1.0);
            c.mutation_vector[0] = c.mutation_vector[0].max(mu);
            c.id = format!(
                "m-{:08x}",
                hash_u64(&format!("{}|{}|{}", self.id, op.label(), c.text())) as u32
            );
        }
        children
    }
}

fn jaccard_distance(a: &[String], b: &[String]) -> f32 {
    if a.is_empty() && b.is_empty() {
        return 0.0;
    }
    let mut sa: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
    let mut sb: Vec<&str> = b.iter().map(|s| s.as_str()).collect();
    sa.sort_unstable();
    sa.dedup();
    sb.sort_unstable();
    sb.dedup();
    let inter = sa.iter().filter(|x| sb.binary_search(x).is_ok()).count() as f32;
    let union = (sa.len() + sb.len()) as f32 - inter;
    if union <= 0.0 {
        0.0
    } else {
        1.0 - inter / union
    }
}

pub fn semantic_distance(a: &MemeUnit, b: &MemeUnit) -> f32 {
    jaccard_distance(&a.tokens(), &b.tokens())
}

/// Токенизация без пака — только для сравнения юнитов одного языка.
pub fn norm_token(s: &str) -> String {
    normalize_word(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit() -> MemeUnit {
        MemeUnit::from_claim(
            "m-root",
            "family",
            vec!["партия отгружена на склад".into(), "акт приёмки подписан".into()],
            vec!["склад".into()],
            vec!["поставка".into(), "приёмка".into()],
            0.4,
            0.1,
            0.5,
            "item",
        )
    }

    #[test]
    fn mutation_is_deterministic_and_increments_generation() {
        let u = unit();
        let lex = Lexicon { aspects: vec!["риск".into(), "срок".into()], entities: vec!["завод".into()] };
        for op in Operator::ALL {
            let mut r1 = Rng::new(9);
            let mut r2 = Rng::new(9);
            let a = u.mutate(op, &mut r1, &lex, 1);
            let b = u.mutate(op, &mut r2, &lex, 1);
            assert_eq!(a.len(), b.len());
            for (x, y) in a.iter().zip(b.iter()) {
                assert_eq!(x.id, y.id);
                assert_eq!(x.text(), y.text());
                assert_eq!(x.generation, 1);
            }
        }
    }

    #[test]
    fn fragment_splits_and_marks_parts() {
        let u = unit();
        let lex = Lexicon::default();
        let mut rng = Rng::new(1);
        let parts = u.mutate(Operator::Fragment, &mut rng, &lex, 1);
        assert_eq!(parts.len(), 2);
        assert!(parts[0].presuppositions.contains(&"1/2".to_string()));
    }

    #[test]
    fn contamination_uses_corpus_entity_not_constant() {
        let u = unit();
        let lex = Lexicon { aspects: vec![], entities: vec!["некий корпусный термин".into()] };
        let mut rng = Rng::new(2);
        let c = u.mutate(Operator::Contamination, &mut rng, &lex, 1).remove(0);
        assert!(c.entities.iter().any(|e| e == "некий корпусный термин"));
    }
}
