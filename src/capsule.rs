//! Протокол капсул (раздел 5.1 ТЗ): единый конверт для обмена между контурами.
//! Ключевое решение: хэш считается по канонической сериализации (BTreeMap-порядок ключей,
//! без поля sha256), а время — симулированное (sim_time). Wall-clock в хэш не входит,
//! иначе детерминизм из п.6 недостижим по построению.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const SCHEMA_VERSION: &str = "1.0.0";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Producer {
    MemeForge,
    InvariantCore,
    External,
}

impl Producer {
    pub fn label(&self) -> &'static str {
        match self {
            Producer::MemeForge => "MEMEFORGE",
            Producer::InvariantCore => "INVARIANT-CORE",
            Producer::External => "external",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub capsule_id: String,
    pub parent_ids: Vec<String>,
    pub timestamp_utc: String,
    pub sim_time: u64,
    pub source_id: String,
    pub producer_system: Producer,
    pub schema_version: String,
    pub sha256: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// Первичная запись: наблюдение, протокол, прямой замер.
    Primary,
    /// Вторичный пересказ.
    Secondary,
    /// Агрегатор/рекомендательный контур.
    Aggregator,
    /// Синтетический канал (генерация, не факт).
    Synthetic,
}

impl SourceKind {
    pub fn label(&self) -> &'static str {
        match self {
            SourceKind::Primary => "первичный",
            SourceKind::Secondary => "вторичный",
            SourceKind::Aggregator => "агрегатор",
            SourceKind::Synthetic => "синтетика",
        }
    }
}

/// Утверждение о факте, извлечённое из текста или переданное явно.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct FactClaim {
    /// date | number | id | quote
    pub kind: String,
    /// нормализованный ключ утверждения, например "дата.поставка" / "число.партия"
    pub key: String,
    pub value: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Observation {
    pub claim: String,
    pub source_kind: SourceKind,
    pub emotional_charge: f32,
    /// Доля повторяющихся шаблонных шинглов (0..1) — маркер синтетической серии.
    pub template_ratio: f32,
    /// Фаза подачи для детектора синхронности (0..1 по суточному циклу).
    pub tempo_phase: f32,
    /// Явные факты; если пусто — извлекаются парсером из claim.
    pub facts: Vec<FactClaim>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum Payload {
    MemeUnit(crate::meme::MemeUnit),
    GraphSnapshot(Value),
    GameStep(Value),
    Observation(Observation),
    VerificationReport(Value),
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TraceEntry {
    pub stage: String,
    pub rule: String,
    pub detail: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Capsule {
    pub header: Header,
    pub payload: Payload,
    pub trace: Vec<TraceEntry>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex(&h.finalize())
}

/// Устойчивый к перезапускам 64-битный хэш (FNV-1a) для id объектов внутри прогона.
pub fn hash_u64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

pub fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

#[derive(Serialize)]
struct Canonical<'a> {
    header: &'a Header,
    payload: &'a Payload,
    trace: &'a [TraceEntry],
}

impl Capsule {
    /// Собирает капсулу, детерминированно выводя id и sha256 из содержимого.
    /// `stamp` — симулированное время ISO-подобной строкой; в проде допускается wall-clock,
    /// но тогда прогон не воспроизводим и это фиксируется в отчёте.
    pub fn seal(
        parent_ids: Vec<String>,
        sim_time: u64,
        stamp: &str,
        source_id: &str,
        producer: Producer,
        payload: Payload,
        trace: Vec<TraceEntry>,
    ) -> Self {
        let mut header = Header {
            capsule_id: String::new(),
            parent_ids,
            timestamp_utc: stamp.to_string(),
            sim_time,
            source_id: source_id.to_string(),
            producer_system: producer,
            schema_version: SCHEMA_VERSION.to_string(),
            sha256: String::new(),
        };
        let mut cap = Capsule { header, payload, trace };
        let body = cap.canonical_bytes();
        let digest = sha256_hex(&body);
        cap.header.sha256 = digest.clone();
        cap.header.capsule_id = format!("cp-{}", &digest[..16]);
        cap
    }

    pub fn canonical_bytes(&self) -> Vec<u8> {
        let c = Canonical {
            header: &self.header,
            payload: &self.payload,
            trace: &self.trace,
        };
        // serde_json::Map — BTreeMap: ключи отсортированы, порядок стабилен между запусками.
        serde_json::to_vec(&c).expect("капсула сериализуется в память")
    }

    /// Пересчёт хэша как есть: ловит правку payload после выпуска.
    pub fn recomputed_hash(&self) -> String {
        let mut probe = self.clone();
        // id и sha256 выводятся из содержимого, поэтому в канонический вид не входят
        probe.header.sha256 = String::new();
        probe.header.capsule_id = String::new();
        sha256_hex(&probe.canonical_bytes())
    }

    pub fn verify_hash(&self) -> bool {
        self.recomputed_hash() == self.header.sha256 && self.header.capsule_id.ends_with(&self.header.sha256[..16])
    }

    pub fn observations(&self) -> Option<&Observation> {
        match &self.payload {
            Payload::Observation(o) => Some(o),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(text: &str) -> Payload {
        Payload::Observation(Observation {
            claim: text.into(),
            source_kind: SourceKind::Secondary,
            emotional_charge: 0.2,
            template_ratio: 0.1,
            tempo_phase: 0.5,
            facts: vec![],
        })
    }

    #[test]
    fn hash_is_stable_and_self_checking() {
        let a = Capsule::seal(vec![], 3, "2026-01-01T00:00:00Z", "s1", Producer::External, obs("раз"), vec![]);
        let b = Capsule::seal(vec![], 3, "2026-01-01T00:00:00Z", "s1", Producer::External, obs("раз"), vec![]);
        assert_eq!(a.header.sha256, b.header.sha256);
        assert_eq!(a.header.capsule_id, b.header.capsule_id);
        assert!(a.verify_hash());
    }

    #[test]
    fn payload_tampering_breaks_hash() {
        let mut a = Capsule::seal(vec![], 1, "2026-01-01T00:00:00Z", "s1", Producer::External, obs("раз"), vec![]);
        if let Payload::Observation(o) = &mut a.payload {
            o.claim.push_str(" два");
        }
        assert!(!a.verify_hash());
    }

    #[test]
    fn hash_64_hex_chars() {
        let a = Capsule::seal(vec!["p".into()], 1, "t", "s", Producer::MemeForge, obs("x"), vec![]);
        assert_eq!(a.header.sha256.len(), 64);
        assert!(a.header.sha256.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
