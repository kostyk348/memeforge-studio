//! Универсальная модель информационной среды: элементы, утверждения, сущности, темы, факты.
//!
//! Принцип: в коде НЕТ тематических и языковых словарей. Всё выводится из данных:
//!  • сегментация — по свойству письменности (пробельная / безпробельная);
//!  • стоп-слова — языковой пак (данные) + статистика корпуса (df/n);
//!  • сущности — коллокации n-грамм (PMI), без списков имён;
//!  • темы и аспекты — TF-IDF и k-means по самому корпусу;
//!  • факты — Unicode-цифры, маркеры дат из пака, пары кавычек из пака.
//!
//! Языковые знания живут в `assets/langs/*.json` и заменяются без пересборки.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::capsule::hash_u64;
use crate::langs::{LangPack, Langs};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub source_id: String,
    pub url: String,
    pub title: String,
    pub text: String,
    pub published: Option<i64>,
    pub fetched_at: i64,
    pub sha256: String,
    pub lang: String,
    pub meta: BTreeMap<String, String>,
}

impl Item {
    pub fn new(source_id: &str, url: &str, title: &str, text: &str, published: Option<i64>, now: i64) -> Self {
        let clean = normalize_ws(text);
        let hash = crate::capsule::sha256_hex(format!("{}\u{1f}{}\u{1f}{}\u{1f}{}", source_id, title, clean, url).as_bytes());
        Item {
            id: format!("it-{}", &hash[..16]),
            source_id: source_id.to_string(),
            url: url.to_string(),
            title: normalize_ws(title),
            text: clean,
            published,
            fetched_at: now,
            sha256: hash,
            lang: Langs::detect_script(&format!("{} {}", title, text)).to_string(),
            meta: BTreeMap::new(),
        }
    }

    pub fn full_text(&self) -> String {
        if self.title.is_empty() {
            self.text.clone()
        } else if self.text.is_empty() {
            self.title.clone()
        } else {
            format!("{}. {}", self.title, self.text)
        }
    }
}

pub fn normalize_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !space && !out.is_empty() {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(ch);
            space = false;
        }
    }
    out.trim().to_string()
}

/// Нормализация слова: нижний регистр, снятие диакритики (NFD + отбрасывание combining).
pub fn normalize_word(w: &str) -> String {
    let decomposed: String = w.nfd().filter(|c| !unicode_normalization::char::is_combining_mark(*c)).collect();
    decomposed.to_lowercase()
}

/// Сегментация на токены по свойству письменности, а не по языку.
pub fn tokenize(text: &str, pack: &LangPack, extra_stop: &BTreeSet<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if pack.is_unspaced() {
        let mut run = String::new();
        let flush = |run: &mut String, out: &mut Vec<String>| {
            let chars: Vec<char> = run.chars().filter(|c| c.is_alphanumeric()).collect();
            let mut i = 0;
            while i < chars.len() {
                let end = (i + 2).min(chars.len());
                let g: String = chars[i..end].iter().collect();
                if !extra_stop.contains(&g) && !pack.is_stopword(&g) {
                    out.push(g);
                }
                i = end;
            }
            run.clear();
        };
        for ch in text.chars() {
            if ch.is_alphanumeric() {
                run.push(ch);
            } else {
                flush(&mut run, &mut out);
            }
        }
        flush(&mut run, &mut out);
        return out;
    }
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '-' || ch == '\'' || ch == '’' {
            cur.push(ch);
        } else if !cur.is_empty() {
            let t = normalize_word(&cur);
            if t.chars().count() >= 2 && !pack.is_stopword(&t) && !extra_stop.contains(&t) {
                out.push(t);
            }
            cur.clear();
        }
    }
    if !cur.is_empty() {
        let t = normalize_word(&cur);
        if t.chars().count() >= 2 && !pack.is_stopword(&t) && !extra_stop.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// Сырые слова (без фильтра стоп-слов) — для коллокаций и границ сущностей.
pub fn raw_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '-' || ch == '\'' || ch == '’' {
            cur.push(ch);
        } else if !cur.is_empty() {
            out.push(normalize_word(&cur));
            cur.clear();
        }
    }
    if !cur.is_empty() {
        out.push(normalize_word(&cur));
    }
    out
}

pub fn shingles_from_tokens(tokens: &[String], n: usize) -> Vec<u64> {
    if tokens.len() < n {
        return if tokens.is_empty() { Vec::new() } else { vec![hash_u64(&tokens.join(" "))] };
    }
    let mut v: Vec<u64> = tokens.windows(n).map(|w| hash_u64(&w.join(" "))).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Jaccard по множествам токенов: устойчив к порядку и к разной длине фразы.
pub fn set_jaccard(a: &[String], b: &[String]) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut sa: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
    let mut sb: Vec<&str> = b.iter().map(|s| s.as_str()).collect();
    sa.sort_unstable();
    sa.dedup();
    sb.sort_unstable();
    sb.dedup();
    let inter = sa.iter().filter(|x| sb.binary_search(x).is_ok()).count() as f32;
    inter / (sa.len() + sb.len() - inter as usize) as f32
}

/// Скелет утверждения: токены без цифр/дат. Сравнение по скелету ловит
/// «одно и то же утверждение с подменённым числом» — основу противоречий.
pub fn skeleton_tokens(tokens: &[String]) -> Vec<String> {
    tokens
        .iter()
        .filter(|t| !t.chars().any(|c| c.is_ascii_digit() || crate::corpus::digit_value(c).is_some()))
        .cloned()
        .collect()
}

pub fn jaccard(a: &[u64], b: &[u64]) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let (mut i, mut j, mut inter) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Equal => {
                inter += 1;
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
        }
    }
    inter as f32 / (a.len() + b.len() - inter) as f32
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FactKind {
    Date,
    Number,
    Id,
    Quote,
}

impl FactKind {
    pub fn label(&self) -> &'static str {
        match self {
            FactKind::Date => "date",
            FactKind::Number => "number",
            FactKind::Id => "id",
            FactKind::Quote => "quote",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Fact {
    pub kind: FactKind,
    pub key: String,
    pub value: String,
}

/// Значение Unicode-цифры (арабские, деванагари, тайские, фуллвис и т.д.).
pub fn digit_value(c: char) -> Option<u32> {
    let u = c as u32;
    const BLOCKS: &[(u32, u32)] = &[
        (0x0030, 10),
        (0x0660, 10),
        (0x06F0, 10),
        (0x0966, 10),
        (0x09E6, 10),
        (0x0A66, 10),
        (0x0AE6, 10),
        (0x0B66, 10),
        (0x0BE6, 10),
        (0x0C66, 10),
        (0x0CE6, 10),
        (0x0D66, 10),
        (0x0E50, 10),
        (0x0ED0, 10),
        (0x0F20, 10),
        (0x1040, 10),
        (0x17E0, 10),
        (0xFF10, 10),
    ];
    for (start, len) in BLOCKS {
        if u >= *start && u < start + len {
            return Some(u - start);
        }
    }
    None
}

fn is_date_sep(c: char) -> bool {
    c == '.' || c == '/' || c == '-'
}

/// Извлечение проверяемых фактов: даты (числовые, с месяцами пака, CJK-маркеры),
/// числа с единицами, идентификаторы, цитаты в кавычках пака.
pub fn extract_facts(text: &str, pack: &LangPack) -> Vec<Fact> {
    let mut facts: Vec<Fact> = Vec::new();
    collect_numeric_facts(text, pack, &mut facts);
    collect_month_dates(text, pack, &mut facts);
    collect_quotes_and_ids(text, pack, &mut facts);
    facts
}

fn collect_numeric_facts(text: &str, pack: &LangPack, facts: &mut Vec<Fact>) {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    let mut ctx: Vec<String> = Vec::new();
    while i < chars.len() {
        // yyyy-mm-dd и dd.mm.yyyy: проверяем обе позиции
        if i + 10 <= chars.len() {
            let all: Option<Vec<u32>> = (0..10)
                .map(|k| if is_date_sep(chars[i + k]) { Some(99) } else { digit_value(chars[i + k]) })
                .collect();
            if let Some(d) = all {
                if d[4] == 99 && d[7] == 99 {
                    let (y, m, day) = (d[0] * 1000 + d[1] * 100 + d[2] * 10 + d[3], d[5] * 10 + d[6], d[8] * 10 + d[9]);
                    if (1900..=2200).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&day) {
                        facts.push(Fact { kind: FactKind::Date, key: context_key(&ctx), value: format!("{:04}-{:02}-{:02}", y, m, day) });
                        i += 10;
                        continue;
                    }
                }
                if d[2] == 99 && d[5] == 99 {
                    let (day, m, y) = (d[0] * 10 + d[1], d[3] * 10 + d[4], d[6] * 1000 + d[7] * 100 + d[8] * 10 + d[9]);
                    if (1900..=2200).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&day) {
                        facts.push(Fact { kind: FactKind::Date, key: context_key(&ctx), value: format!("{:04}-{:02}-{:02}", y, m, day) });
                        i += 10;
                        continue;
                    }
                }
            }
        }
        // CJK: 2026年12月3日
        if let Some(dv) = digit_value(chars[i]) {
            let mut j = i;
            let mut num = 0u32;
            while j < chars.len() && digit_value(chars[j]).is_some() {
                num = num * 10 + digit_value(chars[j]).unwrap();
                j += 1;
            }
            if j < chars.len() && chars[j] == '年' && (1800..=2300).contains(&num) {
                if let Some((mo, day, len)) = parse_cjk_rest(&chars[j..]) {
                    facts.push(Fact { kind: FactKind::Date, key: context_key(&ctx), value: format!("{:04}-{:02}-{:02}", num, mo, day) });
                    i = j + len;
                    continue;
                }
            }
            let mut val = String::new();
            let mut k = i;
            while k < chars.len() {
                if let Some(d) = digit_value(chars[k]) {
                    val.push(char::from_digit(d, 10).unwrap());
                    k += 1;
                } else if (chars[k] == '.' || chars[k] == ',') && k + 1 < chars.len() && digit_value(chars[k + 1]).is_some() {
                    val.push('.');
                    k += 1;
                } else if (chars[k] == ' ' || chars[k] == '\u{00A0}') && k + 3 < chars.len() && digit_value(chars[k + 1]).is_some() && digit_value(chars[k + 2]).is_some() && digit_value(chars[k + 3]).is_some() {
                    k += 1;
                } else {
                    break;
                }
            }
            let mut e = k;
            while e < chars.len() && chars[e].is_whitespace() {
                e += 1;
            }
            let unit_start = e;
            while e < chars.len() && (chars[e].is_alphanumeric() || chars[e] == '%' || chars[e] == '°') {
                e += 1;
            }
            let unit: String = chars[unit_start..e].iter().collect();
            let unit = if unit.chars().count() <= 12 { unit.to_lowercase() } else { String::new() };
            facts.push(Fact {
                kind: FactKind::Number,
                key: context_key(&ctx),
                value: if unit.is_empty() { val } else { format!("{} {}", val, unit) },
            });
            i = if unit.is_empty() { k } else { e };
            let _ = dv;
            continue;
        }
        if chars[i].is_alphabetic() {
            let start = i;
            // в письменностях без пробелов цифры начинают отдельный токен: «240台»
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '-' || chars[i] == '\'')
                && !(pack.is_unspaced() && digit_value(chars[i]).is_some())
            {
                i += 1;
            }
            let w = normalize_word(&chars[start..i].iter().collect::<String>());
            if !pack.is_stopword(&w) {
                ctx.push(w);
                if ctx.len() > 3 {
                    ctx.remove(0);
                }
            }
            continue;
        }
        if matches!(chars[i], '.' | ';' | '!' | '?' | '。' | '！' | '？' | '؟') {
            ctx.clear();
        }
        i += 1;
    }
}

fn parse_cjk_rest(chars: &[char]) -> Option<(u32, u32, usize)> {
    let mut i = 1;
    let mut mo = 0u32;
    while i < chars.len() && digit_value(chars[i]).is_some() {
        mo = mo * 10 + digit_value(chars[i]).unwrap();
        i += 1;
    }
    if i >= chars.len() || chars[i] != '月' || mo == 0 {
        return None;
    }
    i += 1;
    let mut day = 0u32;
    while i < chars.len() && digit_value(chars[i]).is_some() {
        day = day * 10 + digit_value(chars[i]).unwrap();
        i += 1;
    }
    if i >= chars.len() || chars[i] != '日' || day == 0 {
        return None;
    }
    Some((mo, day, i + 1))
}

fn collect_month_dates(text: &str, pack: &LangPack, facts: &mut Vec<Fact>) {
    if pack.months.is_empty() {
        return;
    }
    let words: Vec<String> = raw_words(text);
    let mut i = 0usize;
    while i < words.len() {
        if let Some(&m) = pack.months.get(&words[i]) {
            let mut day = 0u32;
            let mut year = 0i64;
            for back in 1..=3 {
                if i >= back {
                    let w = &words[i - back];
                    if day == 0 {
                        if let Ok(d) = w.parse::<u32>() {
                            if (1..=31).contains(&d) {
                                day = d;
                                continue;
                            }
                        }
                    }
                    if year == 0 && w.len() == 4 {
                        if let Ok(y) = w.parse::<i64>() {
                            if (1900..=2200).contains(&y) {
                                year = y;
                            }
                        }
                    }
                }
            }
            for fwd in 1..=3 {
                if i + fwd < words.len() {
                    let w = &words[i + fwd];
                    if day == 0 {
                        if let Ok(d) = w.parse::<u32>() {
                            if (1..=31).contains(&d) {
                                day = d;
                                continue;
                            }
                        }
                    }
                    if year == 0 && w.len() == 4 {
                        if let Ok(y) = w.parse::<i64>() {
                            if (1900..=2200).contains(&y) {
                                year = y;
                            }
                        }
                    }
                }
            }
            if day > 0 && year > 0 {
                facts.push(Fact { kind: FactKind::Date, key: "date".into(), value: format!("{:04}-{:02}-{:02}", year, m, day) });
            }
            i += 1;
            continue;
        }
        i += 1;
    }
}

fn collect_quotes_and_ids(text: &str, pack: &LangPack, facts: &mut Vec<Fact>) {
    let chars: Vec<char> = text.chars().collect();
    let mut pairs = pack.quote_pairs();
    if pairs.is_empty() {
        pairs = vec![('«', '»'), ('"', '"'), ('“', '”'), ('„', '“'), ('「', '」')];
    }
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if let Some(&(_, close)) = pairs.iter().find(|(o, _)| *o == c) {
            if let Some(end) = chars[i + 1..].iter().position(|x| *x == close) {
                let val: String = chars[i + 1..i + 1 + end].iter().collect();
                if val.chars().count() >= 8 && end > 0 {
                    facts.push(Fact { kind: FactKind::Quote, key: "quote".into(), value: normalize_ws(&val) });
                }
                i = i + end + 2;
                continue;
            }
        }
        if c == '#' || c == '№' {
            let mut j = i + 1;
            let mut val = String::new();
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '-' || chars[j] == '/') {
                val.push(chars[j]);
                j += 1;
            }
            if !val.is_empty() {
                facts.push(Fact { kind: FactKind::Id, key: "id".into(), value: val });
                i = j;
                continue;
            }
        }
        if c.is_alphabetic() {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '-') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let has_digit = word.chars().any(|x| x.is_numeric());
            let has_alpha = word.chars().any(|x| x.is_alphabetic());
            if has_digit && has_alpha && word.chars().count() >= 4 {
                facts.push(Fact { kind: FactKind::Id, key: "id".into(), value: word.to_uppercase() });
            }
            continue;
        }
        i += 1;
    }
}

fn context_key(ctx: &[String]) -> String {
    if ctx.is_empty() {
        "common".into()
    } else {
        ctx.iter().rev().take(2).cloned().collect::<Vec<_>>().join(" ")
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Person,
    Org,
    Place,
    Product,
    Event,
    Concept,
    Unknown,
}

impl EntityKind {
    pub fn label(&self) -> &'static str {
        match self {
            EntityKind::Person => "person",
            EntityKind::Org => "org",
            EntityKind::Place => "place",
            EntityKind::Product => "product",
            EntityKind::Event => "event",
            EntityKind::Concept => "concept",
            EntityKind::Unknown => "object",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Entity {
    pub surface: String,
    pub norm: String,
    pub kind: EntityKind,
    pub count: u32,
    pub sources: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Claim {
    pub id: String,
    pub item_id: String,
    pub source_id: String,
    pub text: String,
    pub facts: Vec<Fact>,
    pub entities: Vec<String>,
    pub emotional: f32,
    pub template: f32,
    pub published: Option<i64>,
    pub char_len: u32,
    pub lang: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Topic {
    pub id: u32,
    pub label: String,
    pub keywords: Vec<String>,
    pub item_ids: Vec<String>,
    pub aspects: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Corpus {
    pub items: Vec<Item>,
    pub claims: Vec<Claim>,
    pub entities: BTreeMap<String, Entity>,
    pub topics: Vec<Topic>,
    pub df: BTreeMap<String, u32>,
    pub stat_stop: BTreeSet<String>,
}

impl Corpus {
    pub fn add_item(&mut self, item: Item) -> bool {
        if self.items.iter().any(|i| i.sha256 == item.sha256) {
            return false;
        }
        self.items.push(item);
        true
    }

    pub fn item(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn source_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = self.items.iter().map(|i| i.source_id.clone()).collect();
        v.sort();
        v.dedup();
        v
    }

    pub fn pack_for(langs: &Langs, code: &str) -> LangPack {
        // в item.lang хранится письменность (cyrl/latn/hani), но пользователь может задать и код пака
        let found = langs
            .pack(code)
            .or_else(|| langs.packs.iter().find(|p| p.script == code))
            .cloned();
        found.unwrap_or_else(|| LangPack {
            code: code.into(),
            script: code.into(),
            sentence_end: vec![".".into(), "!".into(), "?".into()],
            ..Default::default()
        })
    }

    pub fn reindex(&mut self, k_topics: usize, langs: &Langs) {
        self.rebuild_claims(langs);
        self.compute_df(langs);
        self.compute_stat_stop();
        self.rebuild_entities(langs);
        self.rebuild_topics(k_topics, langs);
        self.recompute_template_scores(langs);
    }

    fn compute_df(&mut self, langs: &Langs) {
        self.df.clear();
        for it in &self.items {
            let pack = Self::pack_for(langs, &it.lang);
            let mut seen: Vec<String> = tokenize(&it.full_text(), &pack, &BTreeSet::new());
            seen.sort();
            seen.dedup();
            for t in seen {
                *self.df.entry(t).or_insert(0) += 1;
            }
        }
    }

    fn compute_stat_stop(&mut self) {
        self.stat_stop.clear();
        let n = self.items.len();
        if n < 5 {
            return;
        }
        let stop: Vec<String> = self
            .df
            .iter()
            .filter(|(_, df)| **df as f32 / n as f32 >= 0.6)
            .map(|(t, _)| t.clone())
            .collect();
        for t in stop {
            self.stat_stop.insert(t);
        }
    }

    pub fn tokens_of(&self, text: &str, langs: &Langs, lang: &str) -> Vec<String> {
        let pack = Self::pack_for(langs, lang);
        tokenize(text, &pack, &self.stat_stop)
    }

    /// Сущности — коллокации n-грамм с PMI. Без списков имён.
    fn rebuild_entities(&mut self, langs: &Langs) {
        let stat_stop = self.stat_stop.clone();
        let mut counts: HashMap<String, u32> = HashMap::new();
        let mut sources: HashMap<String, Vec<String>> = HashMap::new();
        let mut word_total: HashMap<String, u32> = HashMap::new();
        let mut total_ngrams = 0u64;

        for it in &self.items {
            let pack = Self::pack_for(langs, &it.lang);
            let words = raw_words(&it.full_text());
            for w in &words {
                if !w.is_empty() {
                    *word_total.entry(w.clone()).or_insert(0) += 1;
                }
            }
            for n in 1..=3usize {
                for win in words.windows(n) {
                    if win.is_empty()
                        || win.iter().any(|w| {
                            pack.is_stopword(w)
                                || stat_stop.contains(w)
                                || w.chars().count() < 2
                                || w.chars().all(|c| c.is_numeric())
                        })
                    {
                        continue;
                    }
                    let phrase = win.join(" ");
                    *counts.entry(phrase.clone()).or_insert(0) += 1;
                    total_ngrams += 1;
                    let sl = sources.entry(phrase).or_default();
                    if !sl.contains(&it.source_id) {
                        sl.push(it.source_id.clone());
                    }
                }
            }
        }

        let total = (total_ngrams as f32).max(1.0);
        let mut scored: Vec<(String, f32, u32)> = Vec::new();
        for (phrase, c) in &counts {
            if *c < 2 {
                continue;
            }
            let parts: Vec<&str> = phrase.split(' ').collect();
            let p_phrase = *c as f32 / total;
            let p_parts: f32 = parts
                .iter()
                .map(|p| (*word_total.get(*p).unwrap_or(&1) as f32 / total).max(1e-6))
                .product();
            let pmi = (p_phrase / p_parts.max(1e-9)).ln();
            let length_bonus = 1.0 + 0.25 * (parts.len() as f32 - 1.0);
            scored.push((phrase.clone(), pmi.max(0.0) * length_bonus * (*c as f32).ln_1p(), *c));
        }
        // порядок должен быть полным: иначе при равных PMI HashMap даёт разный набор между запусками
        scored.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });

        let mut kept: Vec<(String, f32, u32)> = Vec::new();
        for (phrase, score, c) in scored {
            let wc = phrase.split(' ').count();
            let shadowed = kept.iter().any(|(long, _, lc)| {
                long.split(' ').count() > wc && long.contains(&phrase) && (*lc as f32) >= c as f32 * 0.7
            });
            if shadowed {
                continue;
            }
            kept.push((phrase, score, c));
            if kept.len() >= 400 {
                break;
            }
        }

        for (phrase, _, c) in kept {
            let kind = classify_entity(&phrase, langs);
            let norm = phrase.clone();
            let srcs = sources.get(&phrase).cloned().unwrap_or_default();
            self.entities.insert(
                norm.clone(),
                Entity { surface: phrase.clone(), norm, kind, count: c, sources: srcs },
            );
        }
    }

    fn rebuild_topics(&mut self, k_requested: usize, langs: &Langs) {
        let n = self.items.len();
        if n == 0 {
            self.topics.clear();
            return;
        }
        let dim = 256usize;
        let mut vectors: Vec<Vec<f32>> = Vec::with_capacity(n);
        for it in &self.items {
            let mut v = vec![0.0f32; dim];
            for t in self.tokens_of(&it.full_text(), langs, &it.lang) {
                let df = *self.df.get(&t).unwrap_or(&1) as f32;
                let idf = ((n as f32 + 1.0) / (df + 0.5)).ln();
                v[(hash_u64(&t) % dim as u64) as usize] += idf;
            }
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
            for x in &mut v {
                *x /= norm;
            }
            vectors.push(v);
        }
        let k = k_requested.clamp(1, 12).min(n);
        let mut centroids: Vec<Vec<f32>> = (0..k).map(|c| vectors[c * n / k].clone()).collect();
        let mut assign = vec![usize::MAX; n];
        for _ in 0..25 {
            let mut changed = false;
            for (i, v) in vectors.iter().enumerate() {
                let mut best = 0;
                let mut best_d = f32::NEG_INFINITY;
                for (c, cen) in centroids.iter().enumerate() {
                    let d: f32 = v.iter().zip(cen).map(|(a, b)| a * b).sum();
                    if d > best_d {
                        best_d = d;
                        best = c;
                    }
                }
                if assign[i] != best {
                    assign[i] = best;
                    changed = true;
                }
            }
            for c in 0..k {
                let mut sum = vec![0.0f32; dim];
                let mut cnt = 0;
                for (i, v) in vectors.iter().enumerate() {
                    if assign[i] == c {
                        for (s, x) in sum.iter_mut().zip(v) {
                            *s += x;
                        }
                        cnt += 1;
                    }
                }
                if cnt > 0 {
                    let norm = sum.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
                    for x in &mut sum {
                        *x /= norm;
                    }
                    centroids[c] = sum;
                }
            }
            if !changed {
                break;
            }
        }

        let mut topics: Vec<Topic> = Vec::new();
        for c in 0..k {
            let members: Vec<usize> = (0..n).filter(|i| assign[*i] == c).collect();
            if members.is_empty() {
                continue;
            }
            let mut tf: HashMap<String, u32> = HashMap::new();
            for &i in &members {
                for t in self.tokens_of(&self.items[i].full_text(), langs, &self.items[i].lang) {
                    *tf.entry(t).or_insert(0) += 1;
                }
            }
            let mut scored: Vec<(String, f32)> = tf
                .iter()
                .map(|(t, c)| {
                    let df = *self.df.get(t).unwrap_or(&1) as f32;
                    (t.clone(), *c as f32 * ((n as f32 + 1.0) / (df + 0.5)).ln())
                })
                .collect();
            scored.sort_by(|a, b| {
                b.1.partial_cmp(&a.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.0.cmp(&b.0))
            });
            let keywords: Vec<String> = scored.iter().take(8).map(|(t, _)| t.clone()).collect();
            let label = if keywords.len() >= 2 {
                format!("{} · {}", keywords[0], keywords[1])
            } else {
                keywords.first().cloned().unwrap_or_else(|| format!("topic {}", c + 1))
            };
            topics.push(Topic {
                id: c as u32,
                label,
                keywords,
                item_ids: members.iter().map(|i| self.items[*i].id.clone()).collect(),
                aspects: Vec::new(),
            });
        }
        self.topics = topics;
        self.rebuild_aspects(langs);
    }

    fn rebuild_aspects(&mut self, langs: &Langs) {
        for t in 0..self.topics.len() {
            let ids = self.topics[t].item_ids.clone();
            let mut count: HashMap<String, u32> = HashMap::new();
            for id in &ids {
                if let Some(it) = self.item(id) {
                    let toks = self.tokens_of(&it.full_text(), langs, &it.lang);
                    for w in toks.windows(2) {
                        *count.entry(format!("{} {}", w[0], w[1])).or_insert(0) += 1;
                    }
                }
            }
            let mut v: Vec<(String, u32)> = count.into_iter().filter(|(_, c)| *c >= 2).collect();
            v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            let mut aspects: Vec<String> = v.into_iter().take(10).map(|(s, _)| s).collect();
            if aspects.len() < 4 {
                for k in &self.topics[t].keywords {
                    if !aspects.contains(k) {
                        aspects.push(k.clone());
                    }
                    if aspects.len() >= 6 {
                        break;
                    }
                }
            }
            self.topics[t].aspects = aspects;
        }
    }

    fn recompute_template_scores(&mut self, langs: &Langs) {
        let mut freq: HashMap<u64, u32> = HashMap::new();
        for it in &self.items {
            let pack = Self::pack_for(langs, &it.lang);
            let toks = tokenize(&it.full_text(), &pack, &BTreeSet::new());
            for g in shingles_from_tokens(&toks, 5) {
                *freq.entry(g).or_insert(0) += 1;
            }
        }
        let max = freq.values().copied().max().unwrap_or(1).max(1) as f32;
        let mut updates: Vec<(String, f32)> = Vec::new();
        for it in &self.items {
            let pack = Self::pack_for(langs, &it.lang);
            let toks = tokenize(&it.full_text(), &pack, &BTreeSet::new());
            let sh = shingles_from_tokens(&toks, 5);
            if sh.is_empty() {
                continue;
            }
            let score: f32 = sh.iter().map(|g| *freq.get(g).unwrap_or(&1) as f32 / max).sum::<f32>() / sh.len() as f32;
            updates.push((it.id.clone(), score.clamp(0.0, 1.0)));
        }
        for (id, score) in updates {
            for c in self.claims.iter_mut().filter(|c| c.item_id == id) {
                c.template = score;
            }
        }
    }

    pub fn rebuild_claims(&mut self, langs: &Langs) {
        self.claims.clear();
        let items = self.items.clone();
        for it in items {
            let pack = Self::pack_for(langs, &it.lang);
            let min_len = if pack.is_unspaced() { 10 } else { 30 };
            for (k, sent) in split_sentences(&it.full_text(), &pack).into_iter().enumerate() {
                if sent.chars().count() < min_len {
                    continue;
                }
                let facts = extract_facts(&sent, &pack);
                let entities: Vec<String> = raw_words(&sent).windows(2).map(|w| w.join(" ")).take(8).collect();
                let id = format!("cl-{:08x}", hash_u64(&format!("{}|{}|{}", it.id, k, sent)) as u32);
                self.claims.push(Claim {
                    id,
                    item_id: it.id.clone(),
                    source_id: it.source_id.clone(),
                    text: sent.clone(),
                    facts,
                    entities,
                    emotional: emotional_score(&sent, &pack),
                    template: 0.0,
                    published: it.published,
                    char_len: sent.chars().count() as u32,
                    lang: it.lang.clone(),
                });
            }
        }
    }

    pub fn push_claim(&mut self, c: Claim) {
        if !self.claims.iter().any(|x| x.id == c.id) {
            self.claims.push(c);
        }
    }

    pub fn mean_template(&self) -> f32 {
        if self.claims.is_empty() {
            return 0.0;
        }
        self.claims.iter().map(|c| c.template).sum::<f32>() / self.claims.len() as f32
    }
}

pub fn classify_entity(phrase: &str, langs: &Langs) -> EntityKind {
    let lower = phrase.to_lowercase();
    for p in &langs.packs {
        for (kind, hints) in &p.entity_hints {
            if hints.iter().any(|h| lower.contains(&h.to_lowercase())) {
                return match kind.as_str() {
                    "org" => EntityKind::Org,
                    "place" => EntityKind::Place,
                    "event" => EntityKind::Event,
                    "person" => EntityKind::Person,
                    "product" => EntityKind::Product,
                    _ => EntityKind::Unknown,
                };
            }
        }
    }
    if phrase.split(' ').count() >= 3 {
        EntityKind::Concept
    } else {
        EntityKind::Unknown
    }
}

pub fn split_sentences(text: &str, pack: &LangPack) -> Vec<String> {
    let ends = pack.sentence_ends();
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, ch) in chars.iter().enumerate() {
        if *ch == '\n' && !cur.trim().is_empty() {
            out.push(normalize_ws(&cur));
            cur.clear();
            continue;
        }
        cur.push(*ch);
        if ends.contains(ch) {
            let next_ok = chars
                .get(i + 1)
                .map(|c| c.is_whitespace() || matches!(c, '»' | '"' | '”' | ')' | '）'))
                .unwrap_or(true);
            if next_ok && !cur.trim().is_empty() {
                out.push(normalize_ws(&cur));
                cur.clear();
            }
        }
    }
    if !cur.trim().is_empty() {
        out.push(normalize_ws(&cur));
    }
    out
}

pub fn emotional_score(text: &str, pack: &LangPack) -> f32 {
    let low = text.to_lowercase();
    let hits = pack.emotional_markers.iter().filter(|w| low.contains(&w.to_lowercase())).count() as f32;
    let excl = text.matches('!').count() as f32 + text.matches('！').count() as f32;
    let caps = if pack.has_case {
        let upper = text.chars().filter(|c| c.is_uppercase()).count() as f32;
        let alpha = text.chars().filter(|c| c.is_alphabetic()).count().max(1) as f32;
        (upper / alpha * 0.8).min(0.35)
    } else {
        0.0
    };
    (hits * 0.18 + (excl * 0.08).min(0.3) + caps).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn langs() -> Langs {
        Langs::load(Path::new("assets"))
    }

    fn pack(l: &Langs, code: &str) -> LangPack {
        l.pack(code).unwrap().clone()
    }

    #[test]
    fn facts_for_ru_en_zh() {
        let l = langs();
        let f = extract_facts("Партия 240 тонн отгружена 12.03.2026, сказали «мы всё проверили» №4451", &pack(&l, "ru"));
        assert!(f.iter().any(|x| x.kind == FactKind::Date && x.value == "2026-03-12"));
        assert!(f.iter().any(|x| x.kind == FactKind::Number && x.value.starts_with("240")));
        assert!(f.iter().any(|x| x.kind == FactKind::Id && x.value == "4451"));
        assert!(f.iter().any(|x| x.kind == FactKind::Quote));

        let fe = extract_facts("The shipment of 240 units arrived on December 3, 2026.", &pack(&l, "en"));
        assert!(fe.iter().any(|x| x.kind == FactKind::Date && x.value == "2026-12-03"));

        let fz = extract_facts("2026年12月3日，工厂生产了240台设备。", &pack(&l, "zh"));
        assert!(fz.iter().any(|x| x.kind == FactKind::Date && x.value == "2026-12-03"));
        assert!(fz.iter().any(|x| x.kind == FactKind::Number && x.value.starts_with("240")));
    }

    #[test]
    fn tokenization_respects_script_not_language() {
        let l = langs();
        let zh = tokenize("今天我们讨论工厂的生产计划", &pack(&l, "zh"), &BTreeSet::new());
        assert!(!zh.is_empty());
        assert!(zh.iter().all(|t| t.chars().count() <= 2));
        let ru = tokenize("Завод выпустил партию насосов", &pack(&l, "ru"), &BTreeSet::new());
        assert!(ru.contains(&"завод".to_string()));
        assert!(!ru.contains(&"и".to_string()));
    }

    #[test]
    fn topics_and_entities_come_from_data() {
        let l = langs();
        let mut c = Corpus::default();
        let now = 1_700_000_000;
        let docs = [
            ("a", "Футбол: сборная выиграла матч", "Сборная России выиграла матч со счётом 3:1. Тренер похвалил защиту."),
            ("b", "Футбол: травма игрока", "Полузащитник получил травму на тренировке перед матчем сборной."),
            ("c", "Завод: выпуск насосов", "Тепломаш выпустил партию насосов для теплосети. Отгрузка в апреле."),
            ("d", "Завод: ремонт линии", "На заводе Тепломаш завершён ремонт линии, выпуск восстановлен."),
            ("e", "Завод: контракт", "Тепломаш подписал контракт на поставку насосов в мае."),
        ];
        for (src, t, txt) in docs {
            c.add_item(Item::new(src, "", t, txt, Some(now), now));
        }
        c.reindex(2, &l);
        assert_eq!(c.topics.len(), 2);
        assert!(!c.entities.is_empty());
        assert_ne!(c.topics[0].aspects, c.topics[1].aspects);
    }
}
