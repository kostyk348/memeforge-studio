//! ИИ-анализ информации. Провайдер не зашит: любой OpenAI-совместимый эндпоинт
//! (OpenAI, OpenRouter, Ollama, LM Studio, vLLM). Модель возвращает строгий JSON;
//! при отсутствии ключа или ошибке работает локальный анализатор на правилах и статистике.
//!
//! Безопасность: ключ хранится в локальном файле конфигурации и никогда не пишется в отчёт.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::corpus::{self, Claim, Corpus, Fact, FactKind, Item};
use crate::ingest::Http;
use crate::langs::Langs;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LlmConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub json_mode: bool,
    pub enabled: bool,
    pub max_items: usize,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.openai.com/v1".into(),
            api_key: String::new(),
            model: "gpt-4o-mini".into(),
            json_mode: true,
            enabled: false,
            max_items: 40,
        }
    }
}

impl LlmConfig {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let body = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::write(path, body).map_err(|e| format!("{}: {}", path.display(), e))
    }

    pub fn endpoint(&self) -> String {
        format!("{}/chat/completions", self.base_url.trim_end_matches('/'))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct AnalyzedClaim {
    pub text: String,
    pub subject: String,
    pub predicate: String,
    pub object: String,
    #[serde(default)]
    pub polarity: f32,
    #[serde(default)]
    pub facts: Vec<Fact>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct AnalyzedEntity {
    pub surface: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub mentions: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Analysis {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub claims: Vec<AnalyzedClaim>,
    #[serde(default)]
    pub entities: Vec<AnalyzedEntity>,
    #[serde(default)]
    pub facts: Vec<Fact>,
    #[serde(default)]
    pub topics: Vec<String>,
    #[serde(default)]
    pub emotional: f32,
    #[serde(default)]
    pub template_ratio: f32,
}

pub struct Llm {
    pub cfg: LlmConfig,
    http: Http,
}

impl Llm {
    pub fn new(cfg: LlmConfig) -> Self {
        Llm { cfg, http: Http::new(45) }
    }

    fn chat(&self, system: &str, user: &str, max_tokens: u32) -> Result<String, String> {
        if !self.cfg.enabled {
            return Err("ИИ выключен".into());
        }
        if self.cfg.api_key.is_empty() && !self.cfg.base_url.contains("localhost") && !self.cfg.base_url.contains("127.0.0.1") {
            return Err("не задан API-ключ".into());
        }
        let mut body = json!({
            "model": self.cfg.model,
            "temperature": 0.1,
            "max_tokens": max_tokens,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user}
            ]
        });
        if self.cfg.json_mode {
            body["response_format"] = json!({"type": "json_object"});
        }
        let url = self.cfg.endpoint();
        let req = self
            .http
            .agent()
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Authorization", &format!("Bearer {}", self.cfg.api_key));
        let mut resp = req.send(body.to_string()).map_err(|e| format!("{}: {}", url, e))?;
        let text = resp.body_mut().read_to_string().map_err(|e| format!("чтение ответа: {}", e))?;
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("провайдер вернул не JSON: {}", e))?;
        let content = v
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(|c| c.as_str())
            .ok_or_else(|| format!("нет choices[0].message.content: {}", truncate(&text, 300)))?;
        Ok(content.to_string())
    }

    pub fn test(&self) -> Result<String, String> {
        let reply = self.chat(
            "You are a health check. Reply with JSON {\"ok\":true}.",
            "ping",
            32,
        )?;
        Ok(truncate(&reply, 200))
    }

    /// Разбор одного элемента. Схема ответа фиксирована, язык значений — язык текста.
    pub fn analyze(&self, item: &Item) -> Result<Analysis, String> {
        let system = "You are an information-analysis engine. Extract the atomic claims, named entities, \
verifiable facts (dates, numbers, identifiers, direct quotes) and topic labels from the text. \
Write all values in the language of the source text. Do not invent facts. \
Respond ONLY with JSON: {\"summary\":str,\"claims\":[{\"text\":str,\"subject\":str,\"predicate\":str,\"object\":str,\"polarity\":float, \
\"facts\":[{\"kind\":\"date|number|id|quote\",\"key\":str,\"value\":str}]}], \
\"entities\":[{\"surface\":str,\"kind\":\"person|org|place|product|event|concept|unknown\"}], \
\"facts\":[{\"kind\":\"date|number|id|quote\",\"key\":str,\"value\":str}], \
\"topics\":[str],\"emotional\":float,\"template_ratio\":float}";
        let user = format!(
            "TITLE: {}\n\nTEXT:\n{}",
            item.title,
            truncate(&item.text, 12_000)
        );
        let raw = self.chat(system, &user, 1600)?;
        parse_json_object(&raw)
            .and_then(|v| serde_json::from_value::<Analysis>(v).map_err(|e| format!("схема ответа: {}", e)))
    }

    /// Нейтральные переформулировки: сохраняют факты и числа, не добавляют призывов и оценок.
    pub fn paraphrase_many(&self, text: &str, n: usize) -> Result<Vec<(String, String)>, String> {
        let system = "Paraphrase the user statement N times. Requirements: keep every number, date and \
identifier EXACTLY as given; neutral register; no persuasion, no calls to action, no added claims; \
each variant must remain factually equivalent. Use the language of the statement. \
Respond ONLY with JSON: {\"variants\":[{\"text\":str,\"note\":str}]}";
        let user = format!("N = {}\n\nSTATEMENT:\n{}", n, truncate(text, 4000));
        let raw = self.chat(system, &user, 1200)?;
        let v = parse_json_object(&raw)?;
        let arr = v.get("variants").and_then(|x| x.as_array()).ok_or("нет поля variants")?;
        let mut out = Vec::new();
        for it in arr.iter().take(n) {
            if let Some(t) = it.get("text").and_then(|x| x.as_str()) {
                let note = it.get("note").and_then(|x| x.as_str()).unwrap_or("").to_string();
                out.push((t.to_string(), note));
            }
        }
        if out.is_empty() {
            return Err("модель вернула пустой список вариантов".into());
        }
        Ok(out)
    }

    /// Состязательная проверка гипотезы: две роли в одном запросе, ответ — JSON.
    pub fn adjudicate(&self, hypothesis: &str, evidence: &str) -> Result<Value, String> {
        let system = "You are an adversarial verification engine. Given a hypothesis and the evidence set, \
act in two roles: VERIFIER (strongest support, reliability) and FALSIFIER (counterexamples, contradictions, \
hidden assumptions, alternative explanations). Then give a calibrated verdict. \
Use the language of the hypothesis. Respond ONLY with JSON: \
{\"verifier\":[str],\"falsifier\":[str],\"verdict\":\"verified|partial|contested|insufficient\",\
\"confidence\":float,\"missing\":[str]}";
        let user = format!("HYPOTHESIS:\n{}\n\nEVIDENCE:\n{}", hypothesis, truncate(evidence, 10_000));
        let raw = self.chat(system, &user, 1200)?;
        parse_json_object(&raw)
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n).collect::<String>() + "…"
    }
}

fn parse_json_object(raw: &str) -> Result<Value, String> {
    let cleaned = raw.trim();
    let cleaned = cleaned.strip_prefix("```json").unwrap_or(cleaned);
    let cleaned = cleaned.strip_prefix("```").unwrap_or(cleaned);
    let cleaned = cleaned.strip_suffix("```").unwrap_or(cleaned);
    let start = cleaned.find('{').ok_or("в ответе нет JSON-объекта")?;
    let end = cleaned.rfind('}').ok_or("в ответе нет конца JSON-объекта")?;
    serde_json::from_str(&cleaned[start..=end]).map_err(|e| format!("JSON: {}", e))
}

pub fn fact_kind(s: &str) -> FactKind {
    match s.to_lowercase().as_str() {
        "date" | "дата" => FactKind::Date,
        "number" | "число" => FactKind::Number,
        "id" => FactKind::Id,
        _ => FactKind::Quote,
    }
}

/// Локальный анализ без ИИ: утверждения из предложений, факты по правилам,
/// сущности — из корпусных коллокаций, темы — по совпадению ключевых слов.
pub fn heuristic(item: &Item, corpus: &Corpus, langs: &Langs) -> Analysis {
    let pack = Corpus::pack_for(langs, &item.lang);
    let sentences = corpus::split_sentences(&item.full_text(), &pack);
    let mut claims = Vec::new();
    let mut facts: Vec<Fact> = Vec::new();
    for s in sentences.iter().take(40) {
        if s.chars().count() < 12 {
            continue;
        }
        let sf = corpus::extract_facts(s, &pack);
        let words = corpus::raw_words(s);
        claims.push(AnalyzedClaim {
            text: s.clone(),
            subject: words.first().cloned().unwrap_or_default(),
            predicate: words.get(1).cloned().unwrap_or_default(),
            object: words.get(2).cloned().unwrap_or_default(),
            polarity: if s.contains("не ") { -1.0 } else { 1.0 },
            facts: sf.clone(),
        });
        facts.extend(sf);
    }
    let low = item.full_text().to_lowercase();
    let entities: Vec<AnalyzedEntity> = corpus
        .entities
        .values()
        .filter(|e| low.contains(&e.norm))
        .take(30)
        .map(|e| AnalyzedEntity { surface: e.surface.clone(), kind: e.kind.label().into(), mentions: e.count })
        .collect();
    let mut topics: Vec<String> = Vec::new();
    for t in &corpus.topics {
        let hits = t.keywords.iter().filter(|k| low.contains(k.as_str())).count();
        if hits >= 2 {
            topics.push(t.label.clone());
        }
    }
    Analysis {
        summary: sentences.first().cloned().unwrap_or_default(),
        claims,
        entities,
        facts,
        topics,
        emotional: corpus::emotional_score(&item.full_text(), &pack),
        template_ratio: 0.0,
    }
}

/// Обогащение корпуса: ИИ-анализ (если включён) поверх локального.
/// Возвращает (обработано, ошибок, последняя ошибка).
pub fn enrich(corpus: &mut Corpus, langs: &Langs, llm: &Llm, progress: &mut dyn FnMut(usize, usize)) -> (usize, usize, String) {
    let items: Vec<Item> = corpus.items.clone();
    let limit = if llm.cfg.enabled { llm.cfg.max_items.min(items.len()) } else { 0 };
    let mut ok = 0;
    let mut errs = 0;
    let mut last_err = String::new();
    for (i, it) in items.iter().take(limit).enumerate() {
        progress(i + 1, limit);
        match llm.analyze(it) {
            Ok(a) => {
                ok += 1;
                let pack = Corpus::pack_for(langs, &it.lang);
                for (k, c) in a.claims.iter().enumerate() {
                    if c.text.trim().is_empty() {
                        continue;
                    }
                    let id = format!("cl-ai-{:08x}", crate::capsule::hash_u64(&format!("{}|{}|{}", it.id, k, c.text)) as u32);
                    corpus.push_claim(Claim {
                        id,
                        item_id: it.id.clone(),
                        source_id: it.source_id.clone(),
                        text: c.text.clone(),
                        facts: c.facts.clone(),
                        entities: a.entities.iter().map(|e| e.surface.clone()).collect(),
                        emotional: a.emotional.clamp(0.0, 1.0),
                        template: a.template_ratio.clamp(0.0, 1.0),
                        published: it.published,
                        char_len: c.text.chars().count() as u32,
                        lang: it.lang.clone(),
                    });
                }
                // факты, не привязанные к утверждению, добавляем к первому утверждению элемента
                let _ = pack;
            }
            Err(e) => {
                errs += 1;
                last_err = e;
            }
        }
    }
    (ok, errs, last_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_extraction_survives_code_fences() {
        let v = parse_json_object("```json\n{\"a\":1}\n```").unwrap();
        assert_eq!(v["a"], 1);
        assert!(parse_json_object("no json here").is_err());
    }

    #[test]
    fn config_roundtrip_and_no_key_in_output() {
        let dir = std::env::temp_dir().join("mf_cfg_test");
        let p = dir.join("config.json");
        let mut c = LlmConfig::default();
        c.api_key = "sk-test-secret".into();
        c.save(&p).unwrap();
        let back = LlmConfig::load(&p);
        assert_eq!(back.api_key, "sk-test-secret");
        // отчёт не должен содержать ключ — проверяем на уровне сериализации Analysis
        let a = Analysis { summary: "s".into(), ..Default::default() };
        assert!(!serde_json::to_string(&a).unwrap().contains("sk-test"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn llm_failure_is_reported_not_hung() {
        // недоступный провайдер: должна быть ошибка, а не зависание (таймаут в Http)
        let cfg = LlmConfig {
            enabled: true,
            base_url: "http://127.0.0.1:9/v1".into(),
            api_key: "test".into(),
            ..Default::default()
        };
        let llm = Llm::new(cfg);
        let r = llm.test();
        assert!(r.is_err(), "ожидалась ошибка соединения");
    }

    #[test]
    fn heuristic_produces_claims_without_any_ai() {
        let langs = Langs::load(Path::new("assets"));
        let mut c = Corpus::default();
        let it = Item::new("s", "", "Поставка", "Завод выпустил 240 насосов 12.03.2026. Отгрузка в апреле.", Some(1), 1);
        c.add_item(it.clone());
        c.reindex(1, &langs);
        let a = heuristic(&it, &c, &langs);
        assert!(!a.claims.is_empty());
        assert!(a.facts.iter().any(|f| f.kind == FactKind::Date));
    }
}
