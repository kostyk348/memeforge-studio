//! Мост «корпус → юниты симуляции». Ничего не выдумывает: юнит — это кластер
//! близких утверждений из данных, его лексика — аспекты темы и сущности корпуса.

use std::collections::HashMap;

use crate::corpus::{set_jaccard, skeleton_tokens, Corpus};
use crate::langs::Langs;
use crate::meme::{Lexicon, MemeUnit};

pub struct Derived {
    pub units: Vec<MemeUnit>,
    pub lexicons: Vec<Lexicon>,
    /// Оси для метрики семантического дрейфа — аспекты, выведенные из корпуса.
    pub aspect_bins: Vec<String>,
    /// Наблюдаемый концепт (частая сущность) — для метрики Δ_s.
    pub concept: String,
    pub families: Vec<String>,
}

pub fn derive(corpus: &Corpus, langs: &Langs, max_units: usize) -> Derived {
    let mut clusters: Vec<(Vec<String>, Vec<usize>)> = Vec::new();
    let mut claim_sets: Vec<Vec<String>> = Vec::with_capacity(corpus.claims.len());

    for c in &corpus.claims {
        let toks = corpus.tokens_of(&c.text, langs, &c.lang);
        claim_sets.push(skeleton_tokens(&toks));
    }

    // порядок обхода фиксирован: сначала длинные утверждения, затем id — детерминизм
    let mut order: Vec<usize> = (0..corpus.claims.len()).collect();
    order.sort_by(|a, b| {
        corpus.claims[*b]
            .char_len
            .cmp(&corpus.claims[*a].char_len)
            .then(corpus.claims[*a].id.cmp(&corpus.claims[*b].id))
    });

    for idx in order {
        let set = &claim_sets[idx];
        let mut placed = false;
        for (rep_set, members) in clusters.iter_mut() {
            if set_jaccard(rep_set, set) >= 0.55 {
                members.push(idx);
                placed = true;
                break;
            }
        }
        if !placed && clusters.len() < max_units {
            clusters.push((set.clone(), vec![idx]));
        }
    }

    let topic_of_item: HashMap<String, usize> = corpus
        .topics
        .iter()
        .flat_map(|t| t.item_ids.iter().cloned().map(move |id| (id, t.id as usize)))
        .collect();

    let mut units: Vec<MemeUnit> = Vec::new();
    let mut lexicons: Vec<Lexicon> = Vec::new();
    let mut aspect_counter: HashMap<String, u32> = HashMap::new();
    let mut entity_counter: HashMap<String, u32> = HashMap::new();

    for (rep, members) in clusters.iter() {
        let rep_claim = &corpus.claims[members[0]];
        let topic = topic_of_item.get(&rep_claim.item_id).copied();
        let family = topic
            .and_then(|t| corpus.topics.get(t))
            .map(|t| t.label.clone())
            .unwrap_or_else(|| "general".to_string());
        let aspects: Vec<String> = topic
            .and_then(|t| corpus.topics.get(t))
            .map(|t| t.aspects.clone())
            .unwrap_or_default();

        let text = rep_claim.text.clone();
        let mut entities: Vec<String> = corpus
            .entities
            .values()
            .filter(|e| text.to_lowercase().contains(&e.norm))
            .map(|e| e.surface.clone())
            .take(6)
            .collect();
        if entities.is_empty() {
            entities = corpus
                .entities
                .values()
                .filter(|e| {
                    e.surface.split(' ').any(|w| {
                        let nw = crate::corpus::normalize_word(w);
                        rep.iter().any(|t| *t == nw)
                    })
                })
                .map(|e| e.surface.clone())
                .take(4)
                .collect();
        }

        let emo = members.iter().map(|i| corpus.claims[*i].emotional).sum::<f32>() / members.len() as f32;
        let tpl = members.iter().map(|i| corpus.claims[*i].template).sum::<f32>() / members.len() as f32;
        let phase = rep_claim
            .published
            .map(|p| (p.rem_euclid(86_400) as f32) / 86_400.0)
            .unwrap_or(0.5);
        let props = crate::corpus::split_sentences(
            &text,
            &Corpus::pack_for(langs, &rep_claim.lang),
        );

        let unit = MemeUnit::from_claim(
            &format!("u-{:08x}", crate::capsule::hash_u64(&rep_claim.id) as u32),
            &family,
            if props.is_empty() { vec![text.clone()] } else { props },
            entities.clone(),
            aspects.clone(),
            emo,
            tpl,
            phase,
            &rep_claim.item_id,
        );

        for a in unit.aspects.iter() {
            *aspect_counter.entry(a.clone()).or_insert(0) += 1;
        }
        for e in &entities {
            *entity_counter.entry(e.clone()).or_insert(0) += 1;
        }

        lexicons.push(Lexicon {
            aspects: unit.aspects.clone(),
            entities: corpus.entities.values().map(|e| e.surface.clone()).take(60).collect(),
        });
        units.push(unit);
    }

    let mut bin_pairs: Vec<(String, u32)> = aspect_counter.into_iter().collect();
    bin_pairs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let aspect_bins: Vec<String> = bin_pairs.into_iter().take(8).map(|(s, _)| s).collect();

    let mut ent_pairs: Vec<(String, u32)> = entity_counter.into_iter().collect();
    ent_pairs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let concept = ent_pairs
        .first()
        .map(|(s, _)| s.clone())
        .unwrap_or_else(|| "concept".to_string());

    Derived { units, lexicons, aspect_bins, concept, families: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus::Item;
    use std::path::Path;

    #[test]
    fn units_come_from_claims_not_from_constants() {
        let langs = Langs::load(Path::new("assets"));
        let mut c = Corpus::default();
        let now = 1_700_000_000;
        for (i, txt) in [
            "Завод Тепломаш выпустил партию насосов 12.03.2026 для теплосети города.",
            "Тепломаш отгрузил партию насосов на склад теплосети 13.03.2026.",
            "Сборная выиграла матч со счётом 3:1, тренер похвалил защиту.",
            "Матч сборной завершился победой, защита сыграла надёжно.",
        ]
        .iter()
        .enumerate()
        {
            c.add_item(Item::new(&format!("s{}", i), "", "t", txt, Some(now + i as i64), now));
        }
        c.reindex(2, &langs);
        let d = derive(&c, &langs, 20);
        assert!(!d.units.is_empty());
        assert!(d.units.iter().all(|u| !u.propositions.is_empty()));
        assert!(!d.aspect_bins.is_empty());
        // юниты разных кластеров не совпадают по тексту
        if d.units.len() >= 2 {
            assert_ne!(d.units[0].text(), d.units[1].text());
        }
    }
}
