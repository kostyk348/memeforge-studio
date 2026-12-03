//! Языковые паки как ДАННЫЕ, а не константы в коде. Пак содержит: стоп-слова,
//! названия месяцев, маркеры конца предложения, пары кавычек, маркеры эмоциональной
//! подачи, подсказки типов сущностей и строки интерфейса.
//!
//! Если пака нет — движок всё равно работает: письменность определяется по Unicode,
//! границы слов — по правилам своей письменности, стоп-слова выводятся статистически
//! из корпуса (частые во всех документах токены), анализ — ИИ или коллокации.
//! Пользователь может положить свой пак в `assets/langs/<code>.json` без правки кода.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::Deserialize;

const EMBEDDED_PACKS: &[(&str, &str)] = &[
    ("ru", include_str!("../assets/langs/ru.json")),
    ("en", include_str!("../assets/langs/en.json")),
    ("zh", include_str!("../assets/langs/zh.json")),
    ("ar", include_str!("../assets/langs/ar.json")),
];

const EMBEDDED_UI: &[(&str, &str)] = &[
    ("ru", include_str!("../assets/ui/ru.json")),
    ("en", include_str!("../assets/ui/en.json")),
];

#[derive(Deserialize, Clone, Debug, Default)]
pub struct LangPack {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub name: String,
    /// Основная письменность: latn | cyrl | grek | arab | hebr | hani | kana | hang | deva | thai | armn | geor
    #[serde(default)]
    pub script: String,
    /// Есть ли регистр букв (заглавные). Для Han/Arabic — false, и код это учитывает.
    #[serde(default)]
    pub has_case: bool,
    #[serde(default)]
    pub stopwords: Vec<String>,
    #[serde(default)]
    pub months: BTreeMap<String, u32>,
    #[serde(default)]
    pub sentence_end: Vec<String>,
    #[serde(default)]
    pub quote_pairs: Vec<Vec<String>>,
    #[serde(default)]
    pub emotional_markers: Vec<String>,
    #[serde(default)]
    pub entity_hints: BTreeMap<String, Vec<String>>,
    /// Маркеры дат для письменностей без пробелов: {"year":"年","month":"月","day":"日"}.
    #[serde(default)]
    pub date_tokens: BTreeMap<String, String>,
}

impl LangPack {
    pub fn is_stopword(&self, tok: &str) -> bool {
        self.stopwords.iter().any(|s| s == tok)
    }

    pub fn quote_pairs(&self) -> Vec<(char, char)> {
        self.quote_pairs
            .iter()
            .filter_map(|p| {
                let a = p.get(0)?.chars().next()?;
                let b = p.get(1)?.chars().next()?;
                Some((a, b))
            })
            .collect()
    }

    pub fn sentence_ends(&self) -> Vec<char> {
        let mut v: Vec<char> = self
            .sentence_end
            .iter()
            .filter_map(|s| s.chars().next())
            .collect();
        if v.is_empty() {
            v = vec!['.', '!', '?'];
        }
        v
    }

    /// Письменности без пробелов между словами: сегментация по символам/биграммам.
    pub fn is_unspaced(&self) -> bool {
        matches!(self.script.as_str(), "hani" | "kana" | "thai" | "lao" | "khmr" | "mymr")
    }
}

pub fn default_assets_dir() -> PathBuf {
    // 1) рядом с exe, 2) рядом с текущим каталогом, 3) встроенные данные
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("assets");
            if p.is_dir() {
                return p;
            }
        }
    }
    let cwd = PathBuf::from("assets");
    if cwd.is_dir() {
        cwd
    } else {
        PathBuf::new()
    }
}

pub struct Langs {
    pub packs: Vec<LangPack>,
    ui: BTreeMap<String, String>,
    pub ui_code: String,
    pub assets_dir: PathBuf,
}

impl Langs {
    pub fn load(assets_dir: &Path) -> Langs {
        let mut packs: Vec<LangPack> = Vec::new();
        let dir = assets_dir.join("langs");
        if dir.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("json") {
                        if let Ok(txt) = std::fs::read_to_string(&p) {
                            if let Ok(pk) = serde_json::from_str::<LangPack>(&txt) {
                                if !pk.code.is_empty() {
                                    packs.push(pk);
                                }
                            }
                        }
                    }
                }
            }
        }
        if packs.is_empty() {
            for (_, txt) in EMBEDDED_PACKS {
                if let Ok(pk) = serde_json::from_str::<LangPack>(txt) {
                    packs.push(pk);
                }
            }
        }
        let mut langs = Langs {
            packs,
            ui: BTreeMap::new(),
            ui_code: "ru".into(),
            assets_dir: assets_dir.to_path_buf(),
        };
        langs.set_ui("ru");
        langs
    }

    pub fn pack(&self, code: &str) -> Option<&LangPack> {
        self.packs.iter().find(|p| p.code == code)
    }

    /// Определение письменности по преобладающим диапазонам Unicode. Без словарей.
    pub fn detect_script(text: &str) -> &'static str {
        let mut counts: HashMap<&'static str, u32> = HashMap::new();
        for c in text.chars() {
            let u = c as u32;
            let s = if (0x0400..=0x04FF).contains(&u) {
                "cyrl"
            } else if (0x0370..=0x03FF).contains(&u) {
                "grek"
            } else if (0x0600..=0x06FF).contains(&u) || (0x0750..=0x077F).contains(&u) {
                "arab"
            } else if (0x0590..=0x05FF).contains(&u) {
                "hebr"
            } else if (0x4E00..=0x9FFF).contains(&u) || (0x3400..=0x4DBF).contains(&u) {
                "hani"
            } else if (0x3040..=0x30FF).contains(&u) {
                "kana"
            } else if (0xAC00..=0xD7AF).contains(&u) || (0x1100..=0x11FF).contains(&u) {
                "hang"
            } else if (0x0900..=0x097F).contains(&u) {
                "deva"
            } else if (0x0E00..=0x0E7F).contains(&u) {
                "thai"
            } else if (0x0530..=0x058F).contains(&u) {
                "armn"
            } else if (0x10A0..=0x10FF).contains(&u) {
                "geor"
            } else if c.is_alphabetic() {
                "latn"
            } else {
                continue;
            };
            *counts.entry(s).or_insert(0) += 1;
        }
        counts
            .into_iter()
            .max_by_key(|(_, n)| *n)
            .map(|(s, _)| s)
            .unwrap_or("latn")
    }

    pub fn detect(&self, text: &str) -> LangPack {
        let script = Self::detect_script(text);
        if let Some(p) = self.packs.iter().find(|p| p.script == script) {
            return p.clone();
        }
        // пак для письменности не найден — пустой пак с правилами по умолчанию
        LangPack {
            code: "und".into(),
            name: "Undetermined".into(),
            script: script.into(),
            has_case: !matches!(script, "hani" | "kana" | "arab" | "hebr" | "thai" | "hang"),
            sentence_end: vec![".".into(), "!".into(), "?".into()],
            ..Default::default()
        }
    }

    pub fn set_ui(&mut self, code: &str) {
        self.ui_code = code.to_string();
        self.ui.clear();
        let path = self.assets_dir.join("ui").join(format!("{}.json", code));
        let mut loaded = false;
        if let Ok(txt) = std::fs::read_to_string(&path) {
            if let Ok(m) = serde_json::from_str::<BTreeMap<String, String>>(&txt) {
                self.ui = m;
                loaded = true;
            }
        }
        if !loaded {
            if let Some((_, txt)) = EMBEDDED_UI.iter().find(|(c, _)| *c == code) {
                if let Ok(m) = serde_json::from_str::<BTreeMap<String, String>>(txt) {
                    self.ui = m;
                }
            }
        }
        // английский как резерв, если ключа нет в выбранном языке
        if code != "en" {
            if let Some((_, txt)) = EMBEDDED_UI.iter().find(|(c, _)| *c == "en") {
                if let Ok(m) = serde_json::from_str::<BTreeMap<String, String>>(txt) {
                    for (k, v) in m {
                        self.ui.entry(k).or_insert(v);
                    }
                }
            }
        }
    }

    pub fn t(&self, key: &str) -> String {
        self.ui.get(key).cloned().unwrap_or_else(|| key.to_string())
    }

    pub fn ui_codes(&self) -> Vec<String> {
        EMBEDDED_UI.iter().map(|(c, _)| c.to_string()).collect()
    }

    pub fn lang_codes(&self) -> Vec<String> {
        self.packs.iter().map(|p| p.code.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_detection_without_dictionaries() {
        assert_eq!(Langs::detect_script("Привет, мир"), "cyrl");
        assert_eq!(Langs::detect_script("Hello world"), "latn");
        assert_eq!(Langs::detect_script("你好，世界"), "hani");
        assert_eq!(Langs::detect_script("مرحبا بالعالم"), "arab");
        assert_eq!(Langs::detect_script("こんにちは"), "kana");
    }

    #[test]
    fn packs_load_and_expose_language_data() {
        let l = Langs::load(Path::new("assets"));
        assert!(l.packs.len() >= 4);
        let ru = l.pack("ru").unwrap();
        assert!(ru.is_stopword("и"));
        assert_eq!(ru.months.get("декабря"), Some(&12));
        assert!(ru.sentence_ends().contains(&'.'));
        let zh = l.pack("zh").unwrap();
        assert!(zh.is_unspaced());
        assert!(!zh.has_case);
    }

    #[test]
    fn ui_strings_are_data_and_have_fallback() {
        let mut l = Langs::load(Path::new("assets"));
        l.set_ui("ru");
        assert_ne!(l.t("nav.collect"), "nav.collect");
        assert_eq!(l.t("нет.такого.ключа"), "нет.такого.ключа");
    }
}
