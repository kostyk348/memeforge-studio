//! Точка входа. Без аргументов — окно. `--selftest` — headless-прогон движка
//! (индекс→симуляция→аудит) с числами в stdout, без GUI.

use std::path::PathBuf;

use memeforge_studio::corpus::Corpus;
use memeforge_studio::derive::derive;
use memeforge_studio::game::GameParams;
use memeforge_studio::invariant;
use memeforge_studio::langs::{default_assets_dir, Langs};
use memeforge_studio::sim::{GraphSpec, Sim};

#[cfg(target_os = "windows")]
fn force_dpi_unaware() {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetProcessDpiAwarenessContext(value: isize) -> i32;
    }
    // DPI_AWARENESS_CONTEXT_UNAWARE = -1: при 150% масштабировании окно и содержимое
    // остаются в одних единицах, иначе eframe получает размер окна без деления на scale
    // factor и правая панель уезжает за край.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(-1);
    }
}

#[cfg(not(target_os = "windows"))]
fn force_dpi_unaware() {}

fn main() {
    force_dpi_unaware();
    let assets = default_assets_dir();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--selftest") {
        selftest(assets);
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--report") {
        let out = args.get(pos + 1).cloned().unwrap_or_else(|| "report.md".into());
        write_demo_report(&assets, &out);
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--digest") {
        if let Some(url) = args.get(pos + 1) {
            digest(&assets, url);
            return;
        }
    }
    if let Some(pos) = args.iter().position(|a| a == "--fetch") {
        if let Some(url) = args.get(pos + 1) {
            fetch_probe(url);
            return;
        }
    }
    let demo = args.iter().any(|a| a == "--demo");
    let tab = match args.iter().position(|a| a == "--tab").and_then(|i| args.get(i + 1)).map(|s| s.as_str()) {
        Some("studio") => memeforge_studio::ui::Tab::Studio,
        Some("collect") => memeforge_studio::ui::Tab::Collect,
        Some("sim") => memeforge_studio::ui::Tab::Sim,
        Some("audit") => memeforge_studio::ui::Tab::Audit,
        Some("settings") => memeforge_studio::ui::Tab::Settings,
        _ => memeforge_studio::ui::Tab::Studio,
    };
    if let Err(e) = memeforge_studio::ui::run(assets, demo, tab) {
        eprintln!("не удалось открыть окно: {}", e);
        std::process::exit(1);
    }
}

fn write_demo_report(assets: &std::path::Path, out: &str) {
    let langs = Langs::load(assets);
    let mut corpus = memeforge_studio::demo::demo_corpus();
    corpus.reindex(3, &langs);
    let rep = invariant::audit(&corpus, &langs, None, 40);
    match std::fs::write(out, rep.to_markdown()) {
        Ok(()) => println!("отчёт записан: {} (гипотез {})", out, rep.hypotheses.len()),
        Err(e) => {
            eprintln!("не удалось записать {}: {}", out, e);
            std::process::exit(1);
        }
    }
}

fn digest(assets: &std::path::Path, url: &str) {
    use memeforge_studio::ingest::Http;
    let langs = Langs::load(assets);
    let http = Http::new(25);
    let mut corpus = Corpus::default();
    match http.fetch_any(url, 1_796_000_000) {
        Ok(items) => {
            for it in items {
                corpus.add_item(it);
            }
        }
        Err(e) => {
            eprintln!("сбор не удался: {}", e);
            std::process::exit(1);
        }
    }
    corpus.reindex(5, &langs);
    println!("источник: {}", url);
    println!("элементов {} · утверждений {} · сущностей {} · тем {}",
        corpus.items.len(), corpus.claims.len(), corpus.entities.len(), corpus.topics.len());
    for t in corpus.topics.iter().take(5) {
        println!("  тема: {} · аспекты: {:?}", t.label, &t.aspects[..t.aspects.len().min(4)]);
    }
    let mut ents: Vec<_> = corpus.entities.values().collect();
    ents.sort_by(|a, b| b.count.cmp(&a.count));
    let names: Vec<String> = ents.iter().take(10).map(|e| format!("{}×{}", e.surface, e.count)).collect();
    println!("  сущности: {}", names.join(", "));
    let rep = invariant::audit(&corpus, &langs, None, 8);
    println!("аудит: гипотез {}", rep.hypotheses.len());
    for h in rep.hypotheses.iter().take(5) {
        println!("  [{}] {:.2} indep={} :: {}", h.status.label(), h.confidence, h.independent_sources,
            h.text.chars().take(100).collect::<String>());
    }
    println!("  ИИ: {}", rep.note);
}

fn fetch_probe(url: &str) {
    use memeforge_studio::ingest::Http;
    let http = Http::new(25);
    match http.fetch_any(url, 1_796_000_000) {
        Ok(items) => {
            println!("URL: {}", url);
            println!("элементов: {}", items.len());
            for it in items.iter().take(5) {
                println!("  [{}] {} · {} симв. · {}", it.source_id, it.title.chars().take(80).collect::<String>(), it.text.chars().count(), it.lang);
            }
            if items.is_empty() {
                std::process::exit(3);
            }
        }
        Err(e) => {
            eprintln!("ошибка сбора: {}", e);
            std::process::exit(1);
        }
    }
}

fn selftest(assets: PathBuf) {
    let langs = Langs::load(&assets);
    println!("== MemeForge Studio selftest ==");
    println!("assets: {}", assets.display());
    println!("языковые паки: {:?}", langs.lang_codes());

    let mut corpus: Corpus = memeforge_studio::demo::demo_corpus();
    println!("демо-корпус: элементов {}", corpus.items.len());
    corpus.reindex(3, &langs);
    println!(
        "после индекса: утверждений {}, сущностей {}, тем {}",
        corpus.claims.len(),
        corpus.entities.len(),
        corpus.topics.len()
    );
    for t in &corpus.topics {
        println!("  тема [{}] kw={:?} aspects={:?}", t.label, t.keywords, t.aspects);
    }
    let mut ents: Vec<_> = corpus.entities.values().collect();
    ents.sort_by(|a, b| b.count.cmp(&a.count));
    for e in ents.iter().take(8) {
        println!("  сущность: {} ×{} ({})", e.surface, e.count, e.kind.label());
    }

    let d = derive(&corpus, &langs, 60);
    println!("юнитов из корпуса: {}, осей дрейфа: {}", d.units.len(), d.aspect_bins.len());
    let spec = GraphSpec { clusters: 3, per_cluster: 10, bridges: 2 };
    let mut sim = Sim::new(42, &spec, d, GameParams::default());
    for _ in 0..200 {
        sim.step();
    }
    let m = sim.last();
    println!(
        "симуляция: тик {}, агентов {}, юнитов {}, передач {}, R={:.3} μ={:.3} Cφ={:.3} Δs={:.3} H={:.3}",
        sim.tick,
        sim.graph.agents.len(),
        sim.units.len(),
        sim.totals.transmissions,
        m.r_m,
        m.mu_m,
        m.c_phi,
        m.delta_s,
        m.h_c
    );
    println!(
        "игра: доминирует {} (доля {:.2}), выплата {:.3}",
        sim.game.dominant.label(),
        sim.game.fractions[sim.game.dominant as usize],
        sim.game.mean_payoff
    );
    let cap = sim.snapshot_capsule();
    println!(
        "капсула: {} sha256 {}… hash_ok {}",
        cap.header.capsule_id,
        &cap.header.sha256[..16],
        cap.verify_hash()
    );

    let report = invariant::audit(&corpus, &langs, None, 20);
    println!("аудит: гипотез {}, источников {}", report.hypotheses.len(), report.sources);
    for h in report.hypotheses.iter().take(6) {
        println!(
            "  [{}] conf {:.2} ci [{:.2};{:.2}] indep {} sup {} drift {:.2} anomaly {:.2} :: {}",
            h.status.label(),
            h.confidence,
            h.ci.0,
            h.ci.1,
            h.independent_sources,
            h.support,
            h.drift,
            h.anomaly,
            h.text.chars().take(90).collect::<String>()
        );
        for c in h.contradictions.iter().take(2) {
            println!("      противоречие: {}", c);
        }
        for i in h.invariants.iter().take(3) {
            println!("      инвариант: {} {} = {}", i.kind.label(), i.key, i.value);
        }
        for mi in h.missing.iter().take(2) {
            println!("      не хватает: {}", mi);
        }
    }

    let d2 = derive(&corpus, &langs, 60);
    let mut sim2 = Sim::new(42, &spec, d2, GameParams::default());
    for _ in 0..200 {
        sim2.step();
    }
    let same = sim2.last().r_m.to_bits() == sim.last().r_m.to_bits()
        && sim2.units.len() == sim.units.len()
        && sim2.totals.transmissions == sim.totals.transmissions;
    println!("детерминизм повторного прогона: {}", if same { "OK" } else { "РАСХОЖДЕНИЕ" });
    if !same {
        std::process::exit(2);
    }
}
