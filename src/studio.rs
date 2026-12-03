//! Центральный рабочий контур: генерация вариантов и верификация утверждения.
//! Используется и GUI («Студия»), и MCP-сервером — логика одна.

use serde::{Deserialize, Serialize};

use crate::analyze::Llm;
use crate::corpus::{Corpus, Item};
use crate::derive::derive;
use crate::invariant::{self, Report};
use crate::langs::Langs;
use crate::meme::Operator;
use crate::rng::Rng;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Variant {
    pub text: String,
    pub operator: String,
    pub drift: f32,
    pub generation: u32,
}

/// Корпус из одного утверждения и (опционально) набора свидетельств.
/// Каждая строка свидетельства — отдельный источник: так работает счёт независимости.
pub fn corpus_from(claim: &str, evidence: &[String], now: i64) -> Corpus {
    let mut c = Corpus::default();
    c.add_item(Item::new("studio-input", "", "", claim, Some(now), now));
    for (i, e) in evidence.iter().enumerate().take(200) {
        let e = e.trim();
        if e.chars().count() < 12 {
            continue;
        }
        c.add_item(Item::new(&format!("evidence-{}", i + 1), "", "", e, Some(now + i as i64), now));
    }
    c
}

pub fn verify(claim: &str, evidence: &[String], langs: &Langs, llm: Option<&Llm>) -> Report {
    let mut c = corpus_from(claim, evidence, 1_796_000_000);
    c.reindex(2, langs);
    invariant::audit(&c, langs, llm, 8)
}

/// Варианты без ИИ: структурные мутации (фрейм/цепочка/пазл/синтаксис/контаминация).
pub fn generate_local(text: &str, langs: &Langs, n: usize, seed: u64) -> Vec<Variant> {
    let mut corpus = corpus_from(text, &[], 1_796_000_000);
    corpus.reindex(1, langs);
    let d = derive(&corpus, langs, 4);
    if d.units.is_empty() {
        return Vec::new();
    }
    let base = d.units[0].clone();
    let lex = d.lexicons.first().cloned().unwrap_or_default();
    let mut rng = Rng::new(seed);
    let mut out = Vec::new();
    for i in 0..n.clamp(1, 24) {
        let op = Operator::ALL[(seed as usize + i) % Operator::ALL.len()];
        if let Some(child) = base.mutate(op, &mut rng, &lex, 1).into_iter().next() {
            out.push(Variant {
                text: child.text(),
                operator: op.label().to_string(),
                drift: child.drift_from_root,
                generation: child.generation,
            });
        }
    }
    out
}

/// Варианты через ИИ: нейтральные переформулировки без призывов и оценок.
/// Если провайдер недоступен — возвращается ошибка, вызывающая сторона падает на локальный режим.
pub fn generate_ai(llm: &Llm, text: &str, n: usize) -> Result<Vec<Variant>, String> {
    let items = llm.paraphrase_many(text, n.clamp(1, 12))?;
    Ok(items
        .into_iter()
        .map(|(t, note)| Variant {
            text: t,
            operator: if note.is_empty() { "ai-paraphrase".into() } else { note },
            drift: 0.0,
            generation: 1,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn langs() -> Langs {
        Langs::load(Path::new("assets"))
    }

    #[test]
    fn verification_marks_single_source_as_insufficient() {
        let l = langs();
        let r = verify("Завод отгрузил 240 насосов 12.03.2026 на склад теплосети.", &[], &l, None);
        assert!(!r.hypotheses.is_empty());
        assert_eq!(r.hypotheses[0].status, crate::invariant::Status::InsufficientData);
    }

    #[test]
    fn verification_sees_contradiction_with_second_source() {
        let l = langs();
        let r = verify(
            "Завод отгрузил 240 насосов 12.03.2026 на склад теплосети по договору поставки.",
            &["Завод отгрузил 180 насосов 13.03.2026 на склад теплосети по договору поставки.".to_string()],
            &l,
            None,
        );
        assert!(r.hypotheses.iter().any(|h| !h.contradictions.is_empty()));
    }

    #[test]
    fn local_generation_is_deterministic_and_nonempty() {
        let l = langs();
        let a = generate_local("Завод отгрузил партию насосов на склад теплосети", &l, 6, 7);
        let b = generate_local("Завод отгрузил партию насосов на склад теплосети", &l, 6, 7);
        assert!(!a.is_empty());
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b.iter()) {
            assert_eq!(x.text, y.text);
            assert_eq!(x.operator, y.operator);
        }
    }
}
