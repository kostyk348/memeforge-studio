//! INVARIANT-CORE: аудит утверждений по корпусу.
//!
//! Что считается доказательством (все числа выводятся, не задаются):
//!  • независимость источников — источники группируются по схожести текстов
//!    (8-граммы, Jaccard ≥ 0.8); каскадные перепечатки считаются одним голосом;
//!  • поддержка — число независимых групп, где встречается утверждение;
//!  • противоречие — один контекстный ключ факта с разными значениями;
//!  • дрейф — 1 − косинус частотных векторов самого раннего и самого позднего варианта;
//!  • аномалия — сочетание шаблонности, эмоционального заряда, всплеска по времени
//!    и фазовой синхронности публикаций.
//!
//! Никаких доменных порогов «для новостей про X»: пороги общие и объяснены ниже.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::analyze::Llm;
use crate::capsule::hash_u64;
use crate::corpus::{jaccard, set_jaccard, shingles_from_tokens, skeleton_tokens, Claim, Corpus, Fact, FactKind};

use crate::langs::Langs;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    VerifiedInvariant,
    PartiallyVerified,
    Contested,
    MemeticAnomaly,
    InsufficientData,
}

impl Status {
    pub fn label(&self) -> &'static str {
        match self {
            Status::VerifiedInvariant => "VERIFIED_INVARIANT",
            Status::PartiallyVerified => "PARTIALLY_VERIFIED",
            Status::Contested => "CONTESTED",
            Status::MemeticAnomaly => "MEMETIC_ANOMALY",
            Status::InsufficientData => "INSUFFICIENT_DATA",
        }
    }

    pub fn color(&self) -> [u8; 3] {
        match self {
            Status::VerifiedInvariant => [52, 180, 120],
            Status::PartiallyVerified => [80, 150, 220],
            Status::Contested => [230, 160, 60],
            Status::MemeticAnomaly => [220, 90, 90],
            Status::InsufficientData => [140, 140, 150],
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Attack {
    pub kind: String,
    pub detail: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Hypothesis {
    pub id: String,
    pub text: String,
    pub claim_ids: Vec<String>,
    pub sources: Vec<String>,
    /// Источники после схлопывания каскадных перепечаток.
    pub independent_sources: u32,
    pub support: u32,
    pub verifier: Vec<String>,
    pub falsifier: Vec<String>,
    pub contradictions: Vec<String>,
    pub invariants: Vec<Fact>,
    pub missing: Vec<String>,
    pub drift: f32,
    pub anomaly: f32,
    pub status: Status,
    pub confidence: f32,
    pub ci: (f32, f32),
    pub published_span: Option<(i64, i64)>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Report {
    pub generated_at: i64,
    pub claims: usize,
    pub sources: usize,
    pub hypotheses: Vec<Hypothesis>,
    pub ai_used: bool,
    pub note: String,
}

impl Report {
    /// Markdown-отчёт для человека: статусы, интервалы, инварианты, противоречия, недостающее.
    pub fn to_markdown(&self) -> String {
        let mut md = String::new();
        md.push_str("# INVARIANT-CORE — калиброванный отчёт\n\n");
        md.push_str(&format!(
            "Утверждений: {} · источников: {} · гипотез: {}\n\n{}\n\n",
            self.claims, self.sources, self.hypotheses.len(), self.note
        ));
        for h in &self.hypotheses {
            md.push_str(&format!(
                "## {} — {:.0}% [{:.2}; {:.2}]\n\n{}\n\n",
                h.status.label(), h.confidence * 100.0, h.ci.0, h.ci.1, h.text
            ));
            md.push_str(&format!(
                "- независимых источников: {}\n- подтверждений: {}\n- дрейф: {:.2}\n- аномальность: {:.2}\n\n",
                h.independent_sources, h.support, h.drift, h.anomaly
            ));
            if !h.invariants.is_empty() {
                md.push_str("**Инварианты**\n");
                for i in &h.invariants {
                    md.push_str(&format!("- {} {} = {}\n", i.kind.label(), i.key, i.value));
                }
                md.push('\n');
            }
            if !h.contradictions.is_empty() {
                md.push_str("**Противоречия**\n");
                for c in &h.contradictions {
                    md.push_str(&format!("- {}\n", c));
                }
                md.push('\n');
            }
            if !h.missing.is_empty() {
                md.push_str("**Чего не хватает**\n");
                for m in &h.missing {
                    md.push_str(&format!("- {}\n", m));
                }
                md.push('\n');
            }
        }
        md
    }
}

fn wilson(success: u32, n: u32) -> (f32, f32) {
    if n == 0 {
        return (0.0, 0.0);
    }
    let z = 1.96f32;
    let p = success as f32 / n as f32;
    let n = n as f32;
    let denom = 1.0 + z * z / n;
    let center = (p + z * z / (2.0 * n)) / denom;
    let half = z * ((p * (1.0 - p) / n + z * z / (4.0 * n * n)).sqrt()) / denom;
    ((center - half).clamp(0.0, 1.0), (center + half).clamp(0.0, 1.0))
}

fn text_vector(text: &str, dim: usize) -> Vec<f32> {
    let mut v = vec![0.0f32; dim];
    for w in crate::corpus::raw_words(text) {
        v[(hash_u64(&w) % dim as u64) as usize] += 1.0;
    }
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
    for x in &mut v {
        *x /= norm;
    }
    v
}

/// Независимость: группируем источники по схожести их лучших текстов.
/// Две перепечатки одного релиза дают один голос, разные наблюдения — два.
fn independent_groups(corpus: &Corpus, langs: &Langs, claim_ids: &[String]) -> (u32, Vec<String>) {
    let mut per_source: BTreeMap<String, String> = BTreeMap::new();
    for id in claim_ids {
        if let Some(c) = corpus.claims.iter().find(|c| &c.id == id) {
            let e = per_source.entry(c.source_id.clone()).or_insert_with(String::new);
            if c.text.len() > e.len() {
                *e = c.text.clone();
            }
        }
    }
    let mut sets: Vec<(String, Vec<u64>)> = Vec::new();
    for (src, text) in &per_source {
        let toks = corpus.tokens_of(text, langs, "und");
        let sh = shingles_from_tokens(&toks, 8);
        let mut placed = false;
        for (_, existing) in sets.iter_mut() {
            if jaccard(existing, &sh) >= 0.8 {
                placed = true;
                break;
            }
        }
        if !placed {
            sets.push((src.clone(), sh));
        }
    }
    (sets.len() as u32, per_source.keys().cloned().collect())
}

fn phase_coherence(times: &[i64]) -> f32 {
    if times.is_empty() {
        return 0.0;
    }
    let (mut sx, mut sy) = (0.0f32, 0.0f32);
    for t in times {
        let frac = t.rem_euclid(86_400) as f32 / 86_400.0;
        sx += (frac * std::f32::consts::TAU).cos();
        sy += (frac * std::f32::consts::TAU).sin();
    }
    ((sx * sx + sy * sy).sqrt() / times.len() as f32).clamp(0.0, 1.0)
}

fn burst(times: &[i64]) -> f32 {
    if times.len() < 3 {
        return 0.0;
    }
    let mut sorted = times.to_vec();
    sorted.sort_unstable();
    let mut best = 0usize;
    for i in 0..sorted.len() {
        let end = sorted[i] + 6 * 3600;
        let count = sorted[i..].iter().take_while(|t| **t <= end).count();
        best = best.max(count);
    }
    (best as f32 / sorted.len() as f32).clamp(0.0, 1.0)
}

fn parse_facts(v: &Value) -> Vec<Fact> {
    v.get("facts")
        .and_then(|f| f.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|f| {
                    Some(Fact {
                        kind: crate::analyze::fact_kind(f.get("kind")?.as_str()?),
                        key: f.get("key").and_then(|k| k.as_str()).unwrap_or("common").to_string(),
                        value: f.get("value")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Основной аудит. `llm` используется, если включён; иначе работают структурные проверки.
pub fn audit(corpus: &Corpus, langs: &Langs, llm: Option<&Llm>, max_hypotheses: usize) -> Report {
    // Группировка по скелету утверждения (без чисел и дат): одно и то же
    // утверждение с подменённым значением обязано попасть в одну гипотезу.
    let mut clusters: Vec<(Vec<String>, Vec<usize>)> = Vec::new();
    let mut sets: Vec<Vec<String>> = Vec::with_capacity(corpus.claims.len());
    for c in &corpus.claims {
        let toks = corpus.tokens_of(&c.text, langs, &c.lang);
        sets.push(skeleton_tokens(&toks));
    }
    let mut order: Vec<usize> = (0..corpus.claims.len()).collect();
    order.sort_by(|a, b| {
        corpus.claims[*b]
            .char_len
            .cmp(&corpus.claims[*a].char_len)
            .then(corpus.claims[*a].id.cmp(&corpus.claims[*b].id))
    });
    // Тема и набор сущностей нужны, чтобы склеить пересказы одного сюжета,
    // которые не совпадают дословно (перевод, смена порядка слов, другая лексика).
    let mut topic_of_item: HashMap<String, u32> = HashMap::new();
    for t in &corpus.topics {
        for id in &t.item_ids {
            topic_of_item.insert(id.clone(), t.id);
        }
    }
    let claim_topic: Vec<Option<u32>> = corpus.claims.iter().map(|c| topic_of_item.get(&c.item_id).copied()).collect();
    let claim_ents: Vec<Vec<String>> = corpus
        .claims
        .iter()
        .map(|c| {
            let low = c.text.to_lowercase();
            corpus
                .entities
                .keys()
                .filter(|e| e.chars().count() >= 3 && low.contains(*e))
                .take(8)
                .cloned()
                .collect()
        })
        .collect();

    for idx in order {
        let mut placed = false;
        for (rep, members) in clusters.iter_mut() {
            let sim = set_jaccard(rep, &sets[idx]) >= 0.55;
            let same_story = claim_topic[idx].is_some()
                && members.iter().any(|m| claim_topic[*m] == claim_topic[idx])
                && claim_ents[idx].iter().filter(|e| claim_ents[members[0]].contains(e)).count() >= 2;
            if sim || (same_story && members.len() < 40) {
                members.push(idx);
                placed = true;
                break;
            }
        }
        if !placed {
            clusters.push((sets[idx].clone(), vec![idx]));
        }
    }
    clusters.sort_by(|a, b| b.1.len().cmp(&a.1.len()));

    let mut hypotheses: Vec<Hypothesis> = Vec::new();
    let mut ai_used = false;
    let mut ai_error: Option<String> = None;

    for (ci, (_, members)) in clusters.iter().take(max_hypotheses).enumerate() {
        let rep_idx = members[0];
        let rep: &Claim = &corpus.claims[rep_idx];
        let claim_ids: Vec<String> = members.iter().map(|i| corpus.claims[*i].id.clone()).collect();
        let (independent, sources) = independent_groups(corpus, langs, &claim_ids);
        let support = members.len() as u32;

        // факты и противоречия
        let mut by_key: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for &m in members.iter() {
            for f in &corpus.claims[m].facts {
                by_key
                    .entry(format!("{:?}|{}", f.kind, f.key))
                    .or_default()
                    .push((f.value.clone(), corpus.claims[m].source_id.clone()));
            }
        }
        let mut contradictions: Vec<String> = Vec::new();
        let mut invariants: Vec<Fact> = Vec::new();
        for (key, vals) in &by_key {
            let mut distinct: Vec<&String> = vals.iter().map(|(v, _)| v).collect();
            distinct.sort();
            distinct.dedup();
            if distinct.len() > 1 {
                contradictions.push(format!(
                    "{}: {}",
                    key.split('|').nth(1).unwrap_or("key"),
                    distinct.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" / ")
                ));
            } else if vals.len() >= 2 && independent >= 2 {
                let kind = if key.starts_with("Date") { FactKind::Date } else if key.starts_with("Number") { FactKind::Number } else if key.starts_with("Id") { FactKind::Id } else { FactKind::Quote };
                invariants.push(Fact { kind, key: key.split('|').nth(1).unwrap_or("key").to_string(), value: distinct[0].clone() });
            }
        }

        // Числа с одинаковой единицей и разными значениями — прямое противоречие,
        // даже если контекстные ключи сформулированы по-разному.
        let mut by_unit: HashMap<String, Vec<String>> = HashMap::new();
        for &m in members.iter() {
            for f in &corpus.claims[m].facts {
                if f.kind == FactKind::Number {
                    let (num, unit) = match f.value.rsplit_once(' ') {
                        Some((n, u)) => (n.to_string(), u.to_string()),
                        None => (f.value.clone(), String::new()),
                    };
                    if !unit.is_empty() && num.chars().all(|c| c.is_ascii_digit() || c == '.') {
                        by_unit.entry(unit).or_default().push(num);
                    }
                }
            }
        }
        for (unit, mut nums) in by_unit {
            nums.sort();
            nums.dedup();
            if nums.len() > 1 {
                let msg = format!("{}: {}", unit, nums.join(" / "));
                if !contradictions.iter().any(|c| c == &msg) {
                    contradictions.push(msg);
                }
            }
        }

        let emo = members.iter().map(|i| corpus.claims[*i].emotional).sum::<f32>() / members.len() as f32;
        let tpl = members.iter().map(|i| corpus.claims[*i].template).sum::<f32>() / members.len() as f32;
        let times: Vec<i64> = members.iter().filter_map(|i| corpus.claims[*i].published).collect();
        let span = if times.is_empty() { None } else { Some((*times.iter().min().unwrap(), *times.iter().max().unwrap())) };
        let coh = phase_coherence(&times);
        let bst = burst(&times);

        // дрейф: самый ранний и самый поздний варианты
        let mut by_time: Vec<&Claim> = members.iter().map(|i| &corpus.claims[*i]).collect();
        by_time.sort_by_key(|c| c.published.unwrap_or(0));
        let drift = if by_time.len() >= 2 {
            let a = text_vector(&by_time[0].text, 64);
            let b = text_vector(&by_time[by_time.len() - 1].text, 64);
            1.0 - a.iter().zip(b.iter()).map(|(x, y)| x * y).sum::<f32>().clamp(0.0, 1.0)
        } else {
            0.0
        };

        let fact_count = by_key.len() as f32;
        let anomaly = (0.35 * tpl + 0.25 * emo + 0.25 * bst + 0.15 * coh
            - 0.10 * (fact_count / 4.0).min(1.0))
            .clamp(0.0, 1.0);

        let mut attacks: Vec<Attack> = Vec::new();
        if !contradictions.is_empty() {
            attacks.push(Attack { kind: "contradiction".into(), detail: contradictions[0].clone() });
        }
        if independent <= 1 && support > 1 {
            attacks.push(Attack { kind: "cascade".into(), detail: "все тексты сходятся к одному источнику".into() });
        }
        if tpl > 0.5 {
            attacks.push(Attack { kind: "template".into(), detail: format!("шаблонность {:.2}", tpl) });
        }
        if emo > 0.55 && fact_count < 1.0 {
            attacks.push(Attack { kind: "emotion_without_facts".into(), detail: format!("эмоциональность {:.2}, проверяемых фактов 0", emo) });
        }
        if drift > 0.4 {
            attacks.push(Attack { kind: "drift".into(), detail: format!("дрейф {:.2} между ранним и поздним вариантом", drift) });
        }

        // ИИ-роли: только если включён; ошибка не ломает аудит, а фиксируется
        let mut verifier: Vec<String> = Vec::new();
        let mut falsifier: Vec<String> = Vec::new();
        if let Some(llm) = llm {
            if llm.cfg.enabled {
                let mut evidence = String::new();
                for &m in members.iter().take(6) {
                    let c = &corpus.claims[m];
                    evidence.push_str(&format!("- [{}] {}\n", c.source_id, c.text));
                }
                match llm.adjudicate(&rep.text, &evidence) {
                    Ok(v) => {
                        ai_used = true;
                        if let Some(arr) = v.get("verifier").and_then(|x| x.as_array()) {
                            verifier = arr.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect();
                        }
                        if let Some(arr) = v.get("falsifier").and_then(|x| x.as_array()) {
                            falsifier = arr.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect();
                        }
                        for a in &falsifier {
                            attacks.push(Attack { kind: "ai_falsifier".into(), detail: a.clone() });
                        }
                        // факты от модели, если структурный разбор не нашёл ни одного
                        if by_key.is_empty() {
                            for f in parse_facts(&v) {
                                by_key.entry(format!("{:?}|{}", f.kind, f.key)).or_default().push((f.value, "ai".into()));
                            }
                        }
                    }
                    Err(e) => ai_error = Some(e),
                }
            }
        }

        let total_facts = by_key.len() as u32;

        let mut missing: Vec<String> = Vec::new();
        if independent < 2 {
            missing.push("нет второго независимого источника".into());
        }
        if total_facts == 0 {
            missing.push("нет проверяемых атомарных фактов (даты/числа/идентификаторы/цитаты)".into());
        }
        if times.is_empty() {
            missing.push("неизвестно время публикаций — нельзя проверить всплеск".into());
        }
        if contradictions.is_empty() && independent < 3 {
            missing.push("нужен первичный документ (акт, протокол, прямой замер)".into());
        }

        let status = if support >= 2 && anomaly >= 0.62 {
            // каскад/шаблонная волна важнее «мало данных»: это и есть предмет детектора
            Status::MemeticAnomaly
        } else if support < 2 || (total_facts == 0 && independent < 2) {
            Status::InsufficientData
        } else if independent >= 2 && (!contradictions.is_empty() || drift > 0.45) {
            // спорным утверждение делает сравнение вариантов, а не одиночная цитата
            Status::Contested
        } else if independent >= 3 && !invariants.is_empty() && drift < 0.2 {
            Status::VerifiedInvariant
        } else {
            Status::PartiallyVerified
        };

        // Достоверность — это уверенность В САМОМ ВЕРДИКТЕ, поэтому она зависит от статуса:
        // для аномалии её определяет сила аномальных признаков, для инварианта — независимость.
        let base_conf = match status {
            Status::MemeticAnomaly => 0.35 + 0.6 * anomaly,
            Status::Contested => 0.45 + 0.35 * (independent as f32 / 3.0).min(1.0),
            Status::VerifiedInvariant => 0.62 + 0.3 * (independent as f32 / 4.0).min(1.0),
            Status::PartiallyVerified => 0.4 + 0.3 * (independent as f32 / 3.0).min(1.0),
            Status::InsufficientData => 0.15 + 0.25 * (support as f32 / 3.0).min(1.0),
        };
        let confidence = (base_conf - contradictions.len() as f32 * 0.05).clamp(0.02, 0.98);
        let n = (support + independent).max(1) as f32;
        let margin = 1.96 * (confidence * (1.0 - confidence) / (n + 2.0)).sqrt();
        let ci = ((confidence - margin).max(0.0), (confidence + margin).min(1.0));

        hypotheses.push(Hypothesis {
            id: format!("h-{:08x}", hash_u64(&rep.id) as u32 ^ support),
            text: rep.text.clone(),
            claim_ids,
            sources,
            independent_sources: independent,
            support,
            verifier,
            falsifier,
            contradictions,
            invariants,
            missing,
            drift,
            anomaly,
            status,
            confidence,
            ci,
            published_span: span,
        });
    }

    let note = match ai_error {
        Some(e) => format!("ИИ-роли недоступны: {}", e),
        None if ai_used => "ИИ-роли верификатора и фальсификатора применены.".into(),
        None => "Локальный аудит: структурные проверки без ИИ.".into(),
    };

    Report {
        generated_at: 0,
        claims: corpus.claims.len(),
        sources: corpus.source_ids().len(),
        hypotheses,
        ai_used,
        note,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus::Item;
    use std::path::Path;

    fn corpus_with(stories: &[(&str, &str, &str, i64)]) -> (Corpus, Langs) {
        let langs = Langs::load(Path::new("assets"));
        let mut c = Corpus::default();
        for (src, title, text, ts) in stories {
            c.add_item(Item::new(src, "", title, text, Some(*ts), 1_700_000_000));
        }
        c.reindex(2, &langs);
        (c, langs)
    }

    #[test]
    fn single_source_is_insufficient() {
        let (c, langs) = corpus_with(&[(
            "only.example",
            "Поставка",
            "Завод отгрузил 240 насосов 12.03.2026 на склад теплосети по договору.",
            1_700_000_000,
        )]);
        let r = audit(&c, &langs, None, 10);
        assert!(!r.hypotheses.is_empty());
        assert_eq!(r.hypotheses[0].status, Status::InsufficientData);
    }

    #[test]
    fn independent_sources_raise_confidence_and_contradictions_flag() {
        let (c, langs) = corpus_with(&[
            ("a.example", "Отгрузка", "Завод отгрузил 240 насосов 12.03.2026 на склад теплосети по договору поставки.", 1_700_000_000),
            ("b.example", "Приёмка", "Завод отгрузил 240 насосов 12.03.2026 на склад теплосети, сообщил источник на предприятии.", 1_700_003_600),
            ("c.example", "Спор", "Завод отгрузил 180 насосов 13.03.2026 на склад теплосети по договору поставки.", 1_700_007_200),
        ]);
        let r = audit(&c, &langs, None, 10);
        assert!(!r.hypotheses.is_empty());
        let h = &r.hypotheses[0];
        assert!(h.independent_sources >= 2, "independent={}", h.independent_sources);
        assert!(!h.contradictions.is_empty(), "должно быть противоречие по числу/дате");
        assert!(matches!(h.status, Status::Contested | Status::MemeticAnomaly));
    }

    #[test]
    fn markdown_report_contains_verdicts() {
        let (c, langs) = corpus_with(&[
            ("a.example", "Отгрузка", "Завод отгрузил 240 насосов 12.03.2026 на склад теплосети по договору поставки.", 1_700_000_000),
            ("b.example", "Спор", "Завод отгрузил 180 насосов 13.03.2026 на склад теплосети по договору поставки.", 1_700_003_600),
        ]);
        let r = audit(&c, &langs, None, 10);
        let md = r.to_markdown();
        assert!(md.contains("INVARIANT-CORE"));
        assert!(md.contains("CONTESTED") || md.contains("PARTIALLY_VERIFIED"));
        assert!(md.contains("насосов"));
    }

    #[test]
    fn wilson_interval_is_sane() {
        let (lo, hi) = wilson(3, 4);
        assert!(lo > 0.3 && hi <= 1.0 && lo < hi);
    }
}
