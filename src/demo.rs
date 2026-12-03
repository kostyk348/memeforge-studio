//! Демонстрационный набор для проверки пайплайна и кнопки «загрузить демо».
//! Это ЯВНО синтетические тексты (example-домены), а не реальные публикации:
//! они нужны, чтобы проверить многоязычность, каскад и противоречия без сети.

use crate::corpus::{Corpus, Item};

pub fn demo_corpus() -> Corpus {
    let mut c = Corpus::default();
    let t0 = 1_796_000_000i64;
    let add = |c: &mut Corpus, src: &str, title: &str, text: &str, dt: i64| {
        c.add_item(Item::new(src, "", title, text, Some(t0 + dt), t0));
    };

    // Сюжет A: поставка оборудования (ru), три источника, один спорный.
    add(&mut c, "industry-a.example", "Отгрузка насосов",
        "Завод «Примермаш» отгрузил 240 насосов 12.03.2026 на склад теплосети. Акт приёмки подписан в тот же день, сообщила пресс-служба предприятия.", 0);
    add(&mut c, "industry-b.example", "Приёмка партии",
        "Склад теплосети принял 240 насосов 12.03.2026. По данным ведомости, акт приёмки подписан без замечаний.", 3600);
    add(&mut c, "industry-c.example", "Спор о партии",
        "Склад теплосети принял 180 насосов 13.03.2026, часть партии осталась у завода из-за дефектов упаковки.", 5400);

    // Сюжет B: энергетика (en), два независимых источника.
    add(&mut c, "energy-wire.example", "Heating output up",
        "District heating output rose 12 percent in November 2026 compared with the same month last year, the operator said on Tuesday.", 7200);
    add(&mut c, "energy-daily.example", "Output growth confirmed",
        "The operator confirmed a 12 percent increase in district heating output for November 2026, citing commissioning of two new boilers.", 9000);

    // Сюжет C: китайский текст (zh), дата в CJK-формате.
    add(&mut c, "cn-industry.example", "设备交付",
        "2026年12月3日，工厂向热网仓库交付了240台设备，验收单当天签署。设备用于冬季供热改造。", 1800);

    // Сюжет D: каскад одинаковых перепечаток (аномалия: один источник + шаблон).
    for (i, src) in ["mirror-1.example", "mirror-2.example", "mirror-3.example", "mirror-4.example"].iter().enumerate() {
        add(&mut c, src, "Срочно: сенсация",
            "СРОЧНО! Шокирующая сенсация: невероятный провал проекта, о котором все молчат. Эксклюзивные подробности появятся позже, следите за обновлениями!",
            600 + i as i64 * 300);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::langs::Langs;
    use std::path::Path;

    #[test]
    fn demo_is_multilingual_and_analysable() {
        let langs = Langs::load(Path::new("assets"));
        let mut c = demo_corpus();
        assert_eq!(c.items.len(), 10);
        c.reindex(3, &langs);
        assert!(c.claims.len() > 5);
        let langs_seen: Vec<String> = c.items.iter().map(|i| i.lang.clone()).collect();
        assert!(langs_seen.contains(&"cyrl".to_string()));
        assert!(langs_seen.contains(&"latn".to_string()));
        assert!(langs_seen.contains(&"hani".to_string()));
        assert!(c.entities.len() > 3);
    }
}
