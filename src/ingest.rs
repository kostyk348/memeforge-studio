//! Сбор данных: произвольные RSS/Atom-ленты, отдельные URL (HTML→текст),
//! локальные файлы и каталоги. Никакой привязки к конкретному изданию:
//! источник — это URL, который пользователь добавил в список.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::corpus::{normalize_ws, Item};

pub const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) MemeForgeStudio/1.0";

pub struct Http {
    agent: ureq::Agent,
}

impl Default for Http {
    fn default() -> Self {
        Self::new(25)
    }
}

impl Http {
    pub fn new(timeout_s: u64) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(timeout_s)))
            .timeout_connect(Some(Duration::from_secs(10)))
            .build()
            .new_agent();
        Http { agent }
    }

    pub fn agent(&self) -> &ureq::Agent {
        &self.agent
    }

    pub fn get_text(&self, url: &str) -> Result<String, String> {
        let mut resp = self
            .agent
            .get(url)
            .header("User-Agent", UA)
            .header("Accept", "application/rss+xml, application/atom+xml, application/xml, text/xml, text/html;q=0.9, */*;q=0.8")
            .call()
            .map_err(|e| format!("{}: {}", url, e))?;
        let status = resp.status().as_u16();
        if status >= 400 {
            return Err(format!("{}: HTTP {}", url, status));
        }
        let mut body = resp.body_mut().read_to_string().map_err(|e| format!("{}: чтение тела: {}", url, e))?;
        if body.len() > 8_000_000 {
            body.truncate(8_000_000);
        }
        Ok(body)
    }

    /// Один URL: лента → набор элементов, страница → один элемент.
    pub fn fetch_any(&self, url: &str, now: i64) -> Result<Vec<Item>, String> {
        let body = self.get_text(url)?;
        let head = body.trim_start_matches('\u{feff}').trim_start();
        if head.starts_with("<?xml") || head.starts_with("<rss") || head.starts_with("<feed") {
            let src = source_id_for(url);
            let items = parse_feed(&body, &src, now);
            if items.is_empty() {
                return Err(format!("{}: лента распознана, но элементов нет", url));
            }
            Ok(items)
        } else {
            let title = extract_title(&body).unwrap_or_else(|| url.to_string());
            let text = html_to_text(&body);
            if text.chars().count() < 120 {
                return Err(format!("{}: текст страницы слишком короткий (JS-рендер?)", url));
            }
            Ok(vec![Item::new(&source_id_for(url), url, &title, &text, None, now)])
        }
    }
}

pub fn source_id_for(url: &str) -> String {
    let host = url
        .split("//")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or("source");
    host.trim_start_matches("www.").to_string()
}

/// Google News как универсальный поиск по RSS. Может быть недоступен у провайдера —
/// тогда пользователь добавляет любые другие ленты; это не ошибка приложения.
pub fn google_news_url(query: &str, lang: &str) -> String {
    let q: String = query
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '+' })
        .collect();
    format!(
        "https://news.google.com/rss/search?q={}&hl={}&gl={}&ceid={}:{}",
        q,
        lang,
        lang.to_uppercase(),
        lang.to_uppercase(),
        lang
    )
}

pub fn parse_feed(xml: &str, source_id: &str, now: i64) -> Vec<Item> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut items: Vec<Item> = Vec::new();

    let mut in_entry = false;
    let mut title = String::new();
    let mut link = String::new();
    let mut desc = String::new();
    let mut date = String::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = e.name().as_ref().to_lowercase();
                match name.as_str() {
                    "item" | "entry" => {
                        in_entry = true;
                        title.clear();
                        link.clear();
                        desc.clear();
                        date.clear();
                    }
                    "title" if in_entry => title = reader.read_text(e.name()).map(|s| s.to_string()).unwrap_or_default(),
                    "link" if in_entry => {
                        // Atom: <link href="..."/>, RSS: <link>...</link>
                        let mut href = None;
                        for a in e.attributes().flatten() {
                            if a.key.as_ref().eq_ignore_ascii_case("href") {
                                href = Some(a.value.to_string());
                            }
                        }
                        link = href.unwrap_or_else(|| reader.read_text(e.name()).map(|s| s.to_string()).unwrap_or_default());
                    }
                    "description" | "summary" | "content" if in_entry => {
                        desc = reader.read_text(e.name()).map(|s| s.to_string()).unwrap_or_default()
                    }
                    "pubdate" | "published" | "updated" | "dc:date" if in_entry => {
                        date = reader.read_text(e.name()).map(|s| s.to_string()).unwrap_or_default()
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let name = e.name().as_ref().to_lowercase();
                if in_entry && name == "link" {
                    for a in e.attributes().flatten() {
                        if a.key.as_ref().eq_ignore_ascii_case("href") {
                            link = a.value.to_string();
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = e.name().as_ref().to_lowercase();
                if name == "item" || name == "entry" {
                    let text = html_to_text(&clean_feed_text(&desc));
                    if !title.is_empty() || text.chars().count() > 40 {
                        let pub_ts = parse_datetime(&date);
                        items.push(Item::new(
                            source_id,
                            &clean_feed_text(&link),
                            &clean_feed_text(&title),
                            &text,
                            pub_ts,
                            now,
                        ));
                    }
                    in_entry = false;
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    items
}

/// HTML → текст без внешних зависимостей: убираем script/style, теги, декодируем сущности.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let lower = html.to_lowercase();
    let bytes = html.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            // пропуск script/style целиком
            let rest = &lower[i..];
            for tag in ["script", "style", "noscript", "svg"] {
                if rest.starts_with(&format!("<{}", tag)) {
                    if let Some(end) = lower[i..].find(&format!("</{}>", tag)) {
                        i += end + tag.len() + 3;
                        break;
                    }
                }
            }
            if let Some(end) = html[i..].find('>') {
                let tag = &lower[i..i + end];
                if tag.starts_with("<br") || tag.starts_with("</p") || tag.starts_with("</div") || tag.starts_with("</h") || tag.starts_with("</li") {
                    out.push('\n');
                }
                i += end + 1;
                continue;
            }
            i += 1;
            continue;
        }
        let ch = html[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    let decoded = decode_entities(&out);
    // схлопываем пустые строки
    let mut lines: Vec<String> = Vec::new();
    for l in decoded.lines() {
        let t = normalize_ws(l);
        if !t.is_empty() {
            lines.push(t);
        }
    }
    lines.join("\n")
}

/// Убирает обёртку CDATA и декодирует сущности — RSS-поля приходят в обоих видах.
pub fn clean_feed_text(s: &str) -> String {
    let t = s.trim();
    let t = t.strip_prefix("<![CDATA[").unwrap_or(t);
    let t = t.strip_suffix("]]>").unwrap_or(t);
    normalize_ws(&decode_entities(t))
}

pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        if let Some(semi) = tail.find(';') {
            let ent = &tail[1..semi.min(10)];
            let rep = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "laquo" => Some('«'),
                "raquo" => Some('»'),
                _ => {
                    if let Some(num) = ent.strip_prefix('#') {
                        let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                            u32::from_str_radix(hex, 16).ok()
                        } else {
                            num.parse::<u32>().ok()
                        };
                        code.and_then(char::from_u32)
                    } else {
                        None
                    }
                }
            };
            if let Some(c) = rep {
                out.push(c);
                rest = &tail[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

pub fn extract_title(html: &str) -> Option<String> {
    let lower = html.to_lowercase();
    if let Some(s) = lower.find("<title") {
        if let Some(gt) = lower[s..].find('>') {
            if let Some(end) = lower[s + gt..].find("</title>") {
                let raw = &html[s + gt + 1..s + gt + end];
                return Some(normalize_ws(&decode_entities(raw)));
            }
        }
    }
    for tag in ["h1", "h2"] {
        if let Some(s) = lower.find(&format!("<{}", tag)) {
            if let Some(gt) = lower[s..].find('>') {
                if let Some(end) = lower[s + gt..].find(&format!("</{}>", tag)) {
                    let raw = html_to_text(&html[s + gt + 1..s + gt + end]);
                    if !raw.is_empty() && raw.chars().count() < 300 {
                        return Some(raw);
                    }
                }
            }
        }
    }
    None
}

/// Разбор RFC-2822 и ISO-8601 в unix-время (UTC-смещение учитывается знаком).
pub fn parse_datetime(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(t) = parse_iso8601(s) {
        return Some(t);
    }
    parse_rfc2822(s)
}

fn parse_iso8601(s: &str) -> Option<i64> {
    // 2026-12-03T05:30:45Z / 2026-12-03T05:30:45+03:00
    let b: Vec<char> = s.chars().collect();
    if b.len() < 19 {
        return None;
    }
    let num = |a: usize, n: usize| -> Option<i64> { s.get(a..a + n)?.parse().ok() };
    let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (h, mi, sec) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let mut off = 0i64;
    if b.len() >= 25 && (b[19] == '+' || b[19] == '-') {
        let oh = num(20, 2)?;
        let om = num(23, 2)?;
        off = (oh * 3600 + om * 60) * if b[19] == '+' { 1 } else { -1 };
    }
    Some(days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60 + sec - off)
}

fn parse_rfc2822(s: &str) -> Option<i64> {
    // Wed, 03 Dec 2026 05:30:45 +0300
    let cleaned = s.replace(',', " ");
    let parts: Vec<&str> = cleaned.split_whitespace().collect();
    let mut nums: Vec<&str> = Vec::new();
    let mut mon = 1i64;
    let mut off = 0i64;
    for p in &parts {
        if let Some(m) = month_num(p) {
            mon = m;
        } else if p.starts_with('+') || (p.starts_with('-') && p.len() == 5 && p[1..].chars().all(|c| c.is_ascii_digit())) {
            if p.len() == 5 {
                let sign = if p.starts_with('+') { 1 } else { -1 };
                let hh: i64 = p[1..3].parse().unwrap_or(0);
                let mm: i64 = p[3..5].parse().unwrap_or(0);
                off = sign * (hh * 3600 + mm * 60);
            }
        } else if p.chars().all(|c| c.is_ascii_digit()) {
            nums.push(p);
        } else if p.contains(':') {
            nums.push(p);
        }
    }
    // nums: [day, year, hh:mm:ss] — но порядок может отличаться (год после месяца)
    let day = nums.iter().find(|p| p.len() <= 2).and_then(|p| p.parse::<i64>().ok())?;
    let year = nums.iter().find(|p| p.len() == 4).and_then(|p| p.parse::<i64>().ok())?;
    let time_s = nums.iter().find(|p| p.contains(':'))?;
    let tp: Vec<i64> = time_s.split(':').filter_map(|x| x.trim().parse().ok()).collect();
    if tp.len() < 2 {
        return None;
    }
    let (h, mi, sec) = (tp[0], tp[1], tp.get(2).copied().unwrap_or(0));
    Some(days_from_civil(year, mon, day) * 86400 + h * 3600 + mi * 60 + sec - off)
}

fn month_num(m: &str) -> Option<i64> {
    let m = m.to_lowercase();
    let idx = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ]
    .iter()
    .position(|x| m.starts_with(x))?;
    Some(idx as i64 + 1)
}

/// Дни от 1970-01-01 (алгоритм Хиннанта, без библиотек).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn load_file(path: &Path, source_id: &str, now: i64) -> Result<Vec<Item>, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    if text.trim_start().starts_with('[') || text.trim_start().starts_with('{') {
        // NDJSON / JSON массив элементов
        if let Ok(v) = serde_json::from_str::<Vec<serde_json::Value>>(&text) {
            return Ok(v.iter().filter_map(|x| item_from_json(x, source_id, now)).collect());
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(arr) = v.get("items").and_then(|x| x.as_array()) {
                return Ok(arr.iter().filter_map(|x| item_from_json(x, source_id, now)).collect());
            }
        }
        return Err(format!("{}: JSON не распознан как список элементов", name));
    }
    if text.contains("<rss") || text.contains("<feed") {
        return Ok(parse_feed(&text, source_id, now));
    }
    Ok(vec![Item::new(source_id, &format!("file://{}", path.display()), name, &text, None, now)])
}

fn item_from_json(v: &serde_json::Value, source_id: &str, now: i64) -> Option<Item> {
    let title = v.get("title").and_then(|x| x.as_str()).unwrap_or("");
    let text = v.get("text").and_then(|x| x.as_str()).or_else(|| v.get("content").and_then(|x| x.as_str()))?;
    let url = v.get("url").and_then(|x| x.as_str()).unwrap_or("");
    let src = v.get("source_id").and_then(|x| x.as_str()).unwrap_or(source_id);
    let published = v.get("published").and_then(|x| x.as_i64()).or_else(|| v.get("published").and_then(|x| x.as_str()).and_then(parse_datetime));
    let mut it = Item::new(src, url, title, text, published, now);
    if let Some(m) = v.get("meta").and_then(|x| x.as_object()) {
        for (k, val) in m {
            it.meta.insert(k.clone(), val.to_string());
        }
    }
    Some(it)
}

pub fn load_dir(dir: &Path, now: i64) -> Result<Vec<Item>, String> {
    let mut out = Vec::new();
    let rd = fs::read_dir(dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
    for entry in rd.flatten().take(500) {
        let p: PathBuf = entry.path();
        if p.is_file() {
            let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
            if matches!(ext.as_str(), "txt" | "md" | "json" | "jsonl" | "xml" | "rss" | "atom") {
                let src = p.file_stem().and_then(|s| s.to_str()).unwrap_or("file").to_string();
                if let Ok(mut items) = load_file(&p, &src, now) {
                    out.append(&mut items);
                }
            }
        }
        if out.len() >= 2000 {
            break;
        }
    }
    if out.is_empty() {
        Err(format!("{}: подходящих файлов не найдено", dir.display()))
    } else {
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel>
<title>Test</title>
<item><title>Первая новость</title><link>https://a.example/1</link>
<description>&lt;p&gt;Текст новости про завод и поставку.&lt;/p&gt;</description>
<pubDate>Wed, 03 Dec 2026 05:30:45 +0300</pubDate></item>
<item><title>Вторая новость</title><link>https://a.example/2</link>
<description>Другой текст, про футбол и матч.</description></item>
</channel></rss>"#;

    const ATOM: &str = r#"<?xml version="1.0"?><feed xmlns="http://www.w3.org/2005/Atom">
<entry><title>Atom entry</title><link href="https://b.example/x"/>
<summary>Текст про выборы и голосование.</summary><updated>2026-12-03T05:30:45Z</updated></entry>
</feed>"#;

    #[test]
    fn parses_rss_and_atom() {
        let r = parse_feed(RSS, "a.example", 1);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].title, "Первая новость");
        assert!(r[0].text.contains("завод"));
        let ts = r[0].published.unwrap();
        // 2026-12-03T02:30:45Z
        assert_eq!(ts, 1_796_265_045);
        let a = parse_feed(ATOM, "b.example", 1);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].url, "https://b.example/x");
    }

    #[test]
    fn html_to_text_drops_scripts_and_decodes() {
        let t = html_to_text("<html><script>var x=1;</script><p>Привет &amp; пока</p></html>");
        assert!(t.contains("Привет & пока"));
        assert!(!t.contains("var x"));
    }

    #[test]
    fn datetime_parsing_covers_both_formats() {
        assert_eq!(parse_datetime("2026-12-03T05:30:45Z"), Some(1_796_275_845));
        assert_eq!(parse_datetime("Wed, 03 Dec 2026 05:30:45 +0000"), Some(1_796_275_845));
    }

    #[test]
    fn source_id_is_host_without_www() {
        assert_eq!(source_id_for("https://www.lenta.ru/rss"), "lenta.ru");
    }
}
