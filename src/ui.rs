//! GUI (egui/eframe): кроссплатформенное нативное окно. Никакого браузера.
//! Вся геометрия — функции от доступной ширины; клики считаются теми же функциями.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::analyze::{heuristic, Llm, LlmConfig};
use crate::capsule::hash_u64;
use crate::corpus::{Claim, Corpus, Item};
use crate::derive::derive;
use crate::game::GameParams;
use crate::ingest::{self, Http};
use crate::invariant::{self, Report};
use crate::langs::Langs;
use crate::sim::{GraphSpec, Sim};

#[derive(Serialize, Deserialize, Clone, Debug)]
struct AppConfig {
    llm: LlmConfig,
    feeds: Vec<String>,
    ui_lang: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self { llm: LlmConfig::default(), feeds: Vec::new(), ui_lang: "ru".into() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Studio,
    Collect,
    Corpus,
    Sim,
    Audit,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StudioMode {
    Generate,
    Verify,
}

enum StudioOut {
    Generated(Vec<crate::studio::Variant>, String),
    Verified(Report),
}

struct CollectResult {
    items: Vec<Item>,
    errors: Vec<String>,
}

struct AiResult {
    claims: Vec<Claim>,
    ok: usize,
    errs: usize,
    last: String,
}

pub struct App {
    langs: Langs,
    cfg: AppConfig,
    cfg_path: PathBuf,
    corpus: Corpus,
    sim: Option<Sim>,
    report: Option<Report>,
    tab: Tab,

    // сбор
    feed_input: String,
    query_input: String,
    log: Vec<String>,
    collect_rx: Option<Receiver<CollectResult>>,
    collecting: bool,
    fetch_done: Arc<AtomicUsize>,
    fetch_total: Arc<AtomicUsize>,

    // корпус
    k_topics: usize,
    filter: String,
    selected_topic: usize,
    ai_rx: Option<Receiver<AiResult>>,
    ai_progress: Arc<AtomicUsize>,
    ai_total: Arc<AtomicUsize>,
    ai_running: bool,

    // симуляция
    seed: u64,
    clusters: usize,
    per_cluster: usize,
    bridges: usize,
    playing: bool,
    speed: f32,
    selected_agent: Option<usize>,
    selected_unit: Option<usize>,

    // аудит
    audit_rx: Option<Receiver<Report>>,
    audit_running: bool,
    selected_hypothesis: usize,

    // студия
    studio_text: String,
    studio_evidence: String,
    studio_mode: StudioMode,
    studio_n: usize,
    studio_busy: bool,
    studio_rx: Option<Receiver<StudioOut>>,
    studio_variants: Vec<crate::studio::Variant>,
    studio_verdict: Option<Report>,
    studio_note: String,

    status: String,
    sized: bool,
    frames: u32,
    test_rx: Option<Receiver<Result<String, String>>>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, assets: PathBuf, demo: bool, tab: Tab) -> Self {
        install_fonts(&cc.egui_ctx);
        // Некоторые окружения (VM/remote desktop) сообщают scale factor 1.5 при физическом
        // разрешении 1:1 — тогда кадр раскладывается шире окна и правая панель обрезается.
        // Для панельного интерфейса фиксируем 1:1 и компенсируем кеглем.
        let reported = cc.egui_ctx.pixels_per_point();
        if reported > 1.05 {
            // zoom factor переживает перерисовки (в отличие от set_pixels_per_point)
            cc.egui_ctx.set_zoom_factor(1.0 / reported);
        }
        crate::theme::apply(&cc.egui_ctx);
        let mut style = (*cc.egui_ctx.style()).clone();
        style.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(15.5));
        style.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(15.5));
        style.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(26.0));
        style.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(13.0));
        cc.egui_ctx.set_style(style);

        let mut langs = Langs::load(&assets);
        let cfg_path = config_path();
        let mut cfg = std::fs::read_to_string(&cfg_path)
            .ok()
            .and_then(|s| serde_json::from_str::<AppConfig>(&s).ok())
            .unwrap_or_default();
        if cfg.feeds.is_empty() {
            // стартовые ленты — данные, которые пользователь может убрать/заменить
            cfg.feeds = vec![
                "https://lenta.ru/rss/news".into(),
                "https://habr.com/ru/rss/news/?fl=ru".into(),
            ];
        }
        langs.set_ui(&cfg.ui_lang);

        let mut app = App {
            langs,
            cfg,
            cfg_path,
            corpus: Corpus::default(),
            sim: None,
            report: None,
            tab: Tab::Collect,
            feed_input: String::new(),
            query_input: String::new(),
            log: vec!["Готово. Добавьте ленту или загрузите демо-набор.".into()],
            collect_rx: None,
            collecting: false,
            fetch_done: Arc::new(AtomicUsize::new(0)),
            fetch_total: Arc::new(AtomicUsize::new(0)),
            k_topics: 4,
            filter: String::new(),
            selected_topic: 0,
            ai_rx: None,
            ai_progress: Arc::new(AtomicUsize::new(0)),
            ai_total: Arc::new(AtomicUsize::new(0)),
            ai_running: false,
            seed: 42,
            clusters: 3,
            per_cluster: 12,
            bridges: 2,
            playing: false,
            speed: 8.0,
            selected_agent: None,
            selected_unit: None,
            audit_rx: None,
            audit_running: false,
            selected_hypothesis: 0,
            studio_text: String::new(),
            studio_evidence: String::new(),
            studio_mode: StudioMode::Verify,
            studio_n: 6,
            studio_busy: false,
            studio_rx: None,
            studio_variants: Vec::new(),
            studio_verdict: None,
            studio_note: String::new(),
            status: "ready".into(),
            sized: false,
            frames: 0,
            test_rx: None,
        };
        if demo {
            app.corpus = crate::demo::demo_corpus();
            let langs_ref = app.langs.clone_ref();
            app.corpus.reindex(app.k_topics, &langs_ref);
            app.push_log("Демонстрационный набор загружен (--demo).");
        }
        app.tab = tab;
        if demo && tab == Tab::Sim {
            app.build_sim();
            if let Some(sim) = &mut app.sim {
                for _ in 0..120 {
                    sim.step();
                }
                app.status = sim.status_line();
            }
        }
        if demo && tab == Tab::Studio {
            app.studio_text = "Завод «Примермаш» отгрузил 240 насосов 12.03.2026 на склад теплосети.".into();
            let evidence = vec![
                "Склад теплосети принял 240 насосов 12.03.2026, акт приёмки подписан без замечаний.".to_string(),
                "Склад теплосети принял 180 насосов 13.03.2026, часть партии осталась у завода.".to_string(),
            ];
            app.studio_evidence = evidence.join("\n");
            let langs_s = app.langs.clone_ref();
            app.studio_verdict = Some(crate::studio::verify(&app.studio_text, &evidence, &langs_s, None));
        }
        if demo && tab == Tab::Audit {
            let r = crate::invariant::audit(&app.corpus, &app.langs.clone_ref(), None, 40);
            app.selected_hypothesis = 0;
            app.report = Some(r);
        }
        app
    }

    fn t(&self, key: &str) -> String {
        self.langs.t(key)
    }

    fn save_cfg(&mut self) {
        if let Ok(body) = serde_json::to_string_pretty(&self.cfg) {
            let _ = std::fs::create_dir_all(self.cfg_path.parent().unwrap_or(&PathBuf::from(".")));
            let _ = std::fs::write(&self.cfg_path, body);
        }
    }

    fn push_log(&mut self, s: impl Into<String>) {
        self.log.push(s.into());
        if self.log.len() > 300 {
            self.log.remove(0);
        }
    }

    fn start_collect(&mut self, urls: Vec<String>) {
        if urls.is_empty() {
            self.push_log(self.t("collect.no_sources"));
            return;
        }
        let (tx, rx) = channel();
        let done = self.fetch_done.clone();
        let total = self.fetch_total.clone();
        total.store(urls.len(), Ordering::Relaxed);
        done.store(0, Ordering::Relaxed);
        self.collect_rx = Some(rx);
        self.collecting = true;
        std::thread::spawn(move || {
            let http = Http::new(25);
            let mut items = Vec::new();
            let mut errors = Vec::new();
            let now = now_ts();
            for u in urls {
                match http.fetch_any(&u, now) {
                    Ok(mut v) => items.append(&mut v),
                    Err(e) => errors.push(e),
                }
                done.fetch_add(1, Ordering::Relaxed);
            }
            let _ = tx.send(CollectResult { items, errors });
        });
    }

    fn poll_collect(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.collect_rx {
            match rx.try_recv() {
                Ok(res) => {
                    let before = self.corpus.items.len();
                    let mut added = 0;
                    for it in res.items {
                        if self.corpus.add_item(it) {
                            added += 1;
                        }
                    }
                    for e in &res.errors {
                        self.push_log(format!("✕ {}", e));
                    }
                    self.push_log(format!("Собрано: +{} новых из {} (было {})", added, "лент", before));
                    if added > 0 {
                        self.reindex();
                    }
                    self.collecting = false;
                    self.collect_rx = None;
                    self.status = format!("{}: {}", self.t("collect.items"), self.corpus.items.len());
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(120));
                }
                Err(_) => {
                    self.collecting = false;
                    self.collect_rx = None;
                }
            }
        }
    }

    fn reindex(&mut self) {
        let langs = self.langs.clone_ref();
        let k = self.k_topics;
        self.corpus.reindex(k, &langs);
        self.push_log(format!(
            "Индекс: элементов {}, утверждений {}, сущностей {}, тем {}",
            self.corpus.items.len(),
            self.corpus.claims.len(),
            self.corpus.entities.len(),
            self.corpus.topics.len()
        ));
    }

    fn build_sim(&mut self) {
        if self.corpus.claims.is_empty() {
            self.status = self.t("sim.need_corpus");
            return;
        }
        let langs = self.langs.clone_ref();
        let d = derive(&self.corpus, &langs, 120);
        if d.units.is_empty() {
            self.status = self.t("sim.need_corpus");
            return;
        }
        let spec = GraphSpec { clusters: self.clusters, per_cluster: self.per_cluster, bridges: self.bridges };
        self.sim = Some(Sim::new(self.seed, &spec, d, GameParams::default()));
        self.selected_agent = None;
        self.selected_unit = None;
        self.playing = false;
        self.status = format!("sim: {}", self.sim.as_ref().map(|s| s.status_line()).unwrap_or_default());
    }

    fn start_ai(&mut self) {
        if self.corpus.items.is_empty() {
            self.status = self.t("err.no_corpus");
            return;
        }
        let (tx, rx) = channel();
        let mut corpus = self.corpus.clone();
        let langs = self.langs.clone_ref();
        let cfg = self.cfg.llm.clone();
        let done = self.ai_progress.clone();
        let total = self.ai_total.clone();
        total.store(if cfg.enabled { cfg.max_items.min(corpus.items.len()) } else { 0 }, Ordering::Relaxed);
        done.store(0, Ordering::Relaxed);
        self.ai_rx = Some(rx);
        self.ai_running = true;
        std::thread::spawn(move || {
            let llm = Llm::new(cfg);
            let mut ok = 0;
            let mut errs = 0;
            let mut last = String::new();
            if llm.cfg.enabled {
                let (o, e, l) = crate::analyze::enrich(&mut corpus, &langs, &llm, &mut |i, _t| {
                    done.store(i, Ordering::Relaxed);
                });
                ok = o;
                errs = e;
                last = l;
            } else {
                // локальный анализ: обогащаем утверждения оценками эмоциональности
                for it in corpus.items.clone() {
                    let a = heuristic(&it, &corpus, &langs);
                    for (k, c) in a.claims.iter().enumerate() {
                        if !corpus.claims.iter().any(|x| x.text == c.text) {
                            corpus.push_claim(Claim {
                                id: format!("cl-h-{:08x}", hash_u64(&format!("{}|{}", it.id, k)) as u32),
                                item_id: it.id.clone(),
                                source_id: it.source_id.clone(),
                                text: c.text.clone(),
                                facts: c.facts.clone(),
                                entities: a.entities.iter().map(|e| e.surface.clone()).collect(),
                                emotional: a.emotional,
                                template: 0.0,
                                published: it.published,
                                char_len: c.text.chars().count() as u32,
                                lang: it.lang.clone(),
                            });
                        }
                    }
                }
            }
            let _ = tx.send(AiResult { claims: corpus.claims, ok, errs, last });
        });
    }

    fn poll_ai(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.ai_rx {
            match rx.try_recv() {
                Ok(res) => {
                    self.corpus.claims = res.claims;
                    let msg = if self.cfg.llm.enabled {
                        format!("ИИ: обработано {}, ошибок {} {}", res.ok, res.errs, res.last)
                    } else {
                        "Локальный анализ применён (ИИ выключен)".to_string()
                    };
                    self.push_log(msg);
                    self.ai_running = false;
                    self.ai_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(150));
                }
                Err(_) => {
                    self.ai_running = false;
                    self.ai_rx = None;
                }
            }
        }
    }

    fn start_audit(&mut self) {
        if self.corpus.claims.is_empty() {
            self.status = self.t("audit.need_corpus");
            return;
        }
        let (tx, rx) = channel();
        let corpus = self.corpus.clone();
        let langs = self.langs.clone_ref();
        let llm = Llm::new(self.cfg.llm.clone());
        self.audit_rx = Some(rx);
        self.audit_running = true;
        std::thread::spawn(move || {
            let r = invariant::audit(&corpus, &langs, Some(&llm), 40);
            let _ = tx.send(r);
        });
    }

    fn poll_audit(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.audit_rx {
            match rx.try_recv() {
                Ok(rep) => {
                    self.selected_hypothesis = 0;
                    self.push_log(format!("Аудит: гипотез {}, источников {}", rep.hypotheses.len(), rep.sources));
                    self.report = Some(rep);
                    self.audit_running = false;
                    self.audit_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(150));
                }
                Err(_) => {
                    self.audit_running = false;
                    self.audit_rx = None;
                }
            }
        }
    }

    fn test_llm(&mut self) {
        let (tx, rx) = channel();
        let cfg = self.cfg.llm.clone();
        self.test_rx = Some(rx);
        std::thread::spawn(move || {
            let llm = Llm::new(cfg);
            let _ = tx.send(llm.test());
        });
    }

    fn poll_test(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.test_rx {
            match rx.try_recv() {
                Ok(res) => {
                    match res {
                        Ok(s) => self.push_log(format!("ИИ: соединение OK — {}", s)),
                        Err(e) => self.push_log(format!("ИИ: ошибка — {}", e)),
                    }
                    self.test_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(150));
                }
                Err(_) => self.test_rx = None,
            }
        }
    }
}

impl App {
    fn export_dir(&self) -> PathBuf {
        let dir = PathBuf::from("docs/exports");
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    fn export_capsule(&mut self) {
        let Some(sim) = &self.sim else { return };
        let cap = sim.snapshot_capsule();
        let path = self.export_dir().join(format!("capsule-{}.json", cap.header.capsule_id));
        match serde_json::to_string_pretty(&cap)
            .map_err(|e| e.to_string())
            .and_then(|body| std::fs::write(&path, body).map_err(|e| e.to_string()))
        {
            Ok(()) => self.push_log(format!("Капсула сохранена: {} (sha256 {}…)", path.display(), &cap.header.sha256[..16])),
            Err(e) => self.push_log(format!("Экспорт капсулы: ошибка {}", e)),
        }
    }

    fn export_report(&mut self) {
        let Some(rep) = &self.report else { return };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let base = self.export_dir().join(format!("report-{}", stamp));
        let md = rep.to_markdown();
        let md_path = base.with_extension("md");
        let json_path = base.with_extension("json");
        let md_res = std::fs::write(&md_path, md);
        let json_res = serde_json::to_string_pretty(rep)
            .map_err(|e| e.to_string())
            .and_then(|b| std::fs::write(&json_path, b).map_err(|e| e.to_string()));
        match (md_res, json_res) {
            (Ok(()), Ok(())) => self.push_log(format!("Отчёт сохранён: {} и {}", md_path.display(), json_path.display())),
            (e1, e2) => self.push_log(format!("Экспорт отчёта: {:?} {:?}", e1.err(), e2.err())),
        }
    }
}

fn event_color(kind: crate::sim::EventKind) -> egui::Color32 {
    use crate::sim::EventKind::*;
    match kind {
        Transmission => egui::Color32::from_rgb(120, 160, 210),
        Mutation => egui::Color32::from_rgb(230, 170, 90),
        Rule => egui::Color32::from_rgb(180, 140, 230),
        Game => egui::Color32::from_rgb(120, 200, 150),
        Snapshot => egui::Color32::from_gray(130),
    }
}

impl App {
    fn tab_name(&self) -> String {
        let key = match self.tab {
            Tab::Studio => "nav.studio",
            Tab::Collect => "nav.collect",
            Tab::Corpus => "nav.corpus",
            Tab::Sim => "nav.sim",
            Tab::Audit => "nav.audit",
            Tab::Settings => "nav.settings",
        };
        self.t(key)
    }

    fn start_studio(&mut self) {
        let text = self.studio_text.trim().to_string();
        if text.chars().count() < 8 {
            self.studio_note = self.t("studio.need_text");
            return;
        }
        let langs = self.langs.clone_ref();
        let llm_cfg = self.cfg.llm.clone();
        let mode = self.studio_mode;
        let n = self.studio_n;
        let evidence: Vec<String> = self
            .studio_evidence
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| l.chars().count() > 8)
            .collect();
        let (tx, rx) = channel();
        self.studio_rx = Some(rx);
        self.studio_busy = true;
        self.studio_note.clear();
        self.studio_variants.clear();
        self.studio_verdict = None;
        std::thread::spawn(move || {
            let llm = Llm::new(llm_cfg.clone());
            match mode {
                StudioMode::Generate => {
                    if llm_cfg.enabled {
                        match crate::studio::generate_ai(&llm, &text, n) {
                            Ok(v) => {
                                let _ = tx.send(StudioOut::Generated(v, "ИИ: нейтральные переформулировки".into()));
                            }
                            Err(e) => {
                                let v = crate::studio::generate_local(&text, &langs, n, 7);
                                let _ = tx.send(StudioOut::Generated(
                                    v,
                                    format!("ИИ недоступен ({}), показан локальный структурный режим", e),
                                ));
                            }
                        }
                    } else {
                        let v = crate::studio::generate_local(&text, &langs, n, 7);
                        let _ = tx.send(StudioOut::Generated(v, "Локальный режим: структурные операторы".into()));
                    }
                }
                StudioMode::Verify => {
                    let rep = crate::studio::verify(&text, &evidence, &langs, Some(&llm));
                    let _ = tx.send(StudioOut::Verified(rep));
                }
            }
        });
    }

    fn poll_studio(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.studio_rx {
            match rx.try_recv() {
                Ok(StudioOut::Generated(v, note)) => {
                    self.studio_variants = v;
                    self.studio_note = note;
                    self.studio_busy = false;
                    self.studio_rx = None;
                }
                Ok(StudioOut::Verified(rep)) => {
                    self.studio_note = rep.note.clone();
                    self.studio_verdict = Some(rep);
                    self.studio_busy = false;
                    self.studio_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(150));
                }
                Err(_) => {
                    self.studio_busy = false;
                    self.studio_rx = None;
                }
            }
        }
    }

    fn ui_studio(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        crate::theme::overline(ui, "ai workbench");
        ui.add_space(2.0);
        crate::theme::title(ui, &self.t("studio.title"));
        ui.label(egui::RichText::new(self.t("studio.subtitle")).color(crate::theme::MUTED).size(13.5));
        ui.add_space(12.0);

        let avail = ui.available_size();
        let left_w = (avail.x * 0.48).clamp(340.0, 640.0);
        let right_w = (avail.x - left_w - 44.0).max(300.0);

        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(left_w, avail.y),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_max_width(left_w);
                    crate::theme::card().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let gen_sel = self.studio_mode == StudioMode::Generate;
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(self.t("studio.mode_generate")).size(14.0),
                                    )
                                    .selected(gen_sel),
                                )
                                .clicked()
                            {
                                self.studio_mode = StudioMode::Generate;
                            }
                            let ver_sel = self.studio_mode == StudioMode::Verify;
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(self.t("studio.mode_verify")).size(14.0),
                                    )
                                    .selected(ver_sel),
                                )
                                .clicked()
                            {
                                self.studio_mode = StudioMode::Verify;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button(self.t("studio.example")).clicked() {
                                    self.studio_text =
                                        "Завод «Примермаш» отгрузил 240 насосов 12.03.2026 на склад теплосети."
                                            .into();
                                    self.studio_evidence = "Склад теплосети принял 240 насосов 12.03.2026, акт приёмки подписан без замечаний.\nСклад теплосети принял 180 насосов 13.03.2026, часть партии осталась у завода.".into();
                                }
                            });
                        });
                        ui.add_space(10.0);
                        crate::theme::overline(ui, &self.t("studio.claim"));
                        let claim_hint = self.t("studio.claim_hint");
                        ui.add(
                            egui::TextEdit::multiline(&mut self.studio_text)
                                .desired_rows(4)
                                .desired_width(f32::INFINITY)
                                .hint_text(claim_hint),
                        );
                        if self.studio_mode == StudioMode::Verify {
                            ui.add_space(10.0);
                            crate::theme::overline(ui, &self.t("studio.evidence"));
                            let ev_hint = self.t("studio.evidence_hint");
                            ui.add(
                                egui::TextEdit::multiline(&mut self.studio_evidence)
                                    .desired_rows(6)
                                    .desired_width(f32::INFINITY)
                                    .hint_text(ev_hint),
                            );
                        }
                        if self.studio_mode == StudioMode::Generate {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("вариантов").size(12.0).color(crate::theme::MUTED));
                                ui.add(egui::DragValue::new(&mut self.studio_n).range(1..=12));
                            });
                        }
                        ui.add_space(12.0);
                        let label = match self.studio_mode {
                            StudioMode::Generate => self.t("studio.run_generate"),
                            StudioMode::Verify => self.t("studio.run_verify"),
                        };
                        let btn = egui::Button::new(
                            egui::RichText::new(label).size(15.0).strong().color(crate::theme::BG),
                        )
                        .fill(crate::theme::GOLD)
                        .min_size(egui::vec2(210.0, 42.0));
                        ui.horizontal(|ui| {
                            if ui.add_enabled(!self.studio_busy, btn).clicked() {
                                self.start_studio();
                            }
                            if self.studio_busy {
                                ui.spinner();
                                ui.label(
                                    egui::RichText::new(self.t("studio.running"))
                                        .color(crate::theme::MUTED)
                                        .size(12.0),
                                );
                            }
                        });
                        if !self.studio_note.is_empty() {
                            ui.add_space(6.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&self.studio_note)
                                        .color(crate::theme::MUTED)
                                        .size(11.5),
                                )
                                .wrap(),
                            );
                        }
                    });
                },
            );

            ui.allocate_ui_with_layout(
                egui::vec2(right_w, avail.y),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_max_width(right_w);
                    if self.studio_variants.is_empty() && self.studio_verdict.is_none() {
                        crate::theme::card().show(ui, |ui| {
                            ui.add_space(18.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    egui::RichText::new("✦").size(28.0).color(crate::theme::GOLD),
                                );
                                ui.add_space(6.0);
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(self.t("studio.empty"))
                                            .color(crate::theme::MUTED)
                                            .size(13.5),
                                    )
                                    .wrap(),
                                );
                            });
                            ui.add_space(18.0);
                        });
                        return;
                    }

                    egui::ScrollArea::vertical().id_salt("studio_results").show(ui, |ui| {
                        if !self.studio_variants.is_empty() {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(self.t("studio.results")).size(17.0).strong());
                                ui.label(
                                    egui::RichText::new(format!("{}", self.studio_variants.len()))
                                        .size(12.0)
                                        .color(crate::theme::MUTED),
                                );
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.button(self.t("studio.to_sim")).clicked() {
                                        self.studio_to_sim();
                                    }
                                });
                            });
                            ui.add_space(4.0);
                            let variants = self.studio_variants.clone();
                            for v in variants {
                                crate::theme::card().show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        crate::theme::badge(ui, &v.operator, crate::theme::TEAL);
                                        ui.label(
                                            egui::RichText::new(format!("Δ {:.2}", v.drift))
                                                .size(10.5)
                                                .color(crate::theme::MUTED),
                                        );
                                    });
                                    ui.add_space(4.0);
                                    ui.add(
                                        egui::Label::new(egui::RichText::new(&v.text).size(14.0)).wrap(),
                                    );
                                });
                                ui.add_space(2.0);
                            }
                        }

                        if let Some(rep) = self.studio_verdict.clone() {
                            if let Some(h) = rep.hypotheses.first() {
                                let col = egui::Color32::from_rgb(
                                    h.status.color()[0],
                                    h.status.color()[1],
                                    h.status.color()[2],
                                );
                                crate::theme::card_hi().show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        crate::theme::badge(ui, h.status.label(), col);
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{:.0}%  [{:.2}; {:.2}]",
                                                h.confidence * 100.0,
                                                h.ci.0,
                                                h.ci.1
                                            ))
                                            .size(13.0)
                                            .color(crate::theme::TEXT),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui.button(self.t("studio.to_audit")).clicked() {
                                                    self.report = Some(rep.clone());
                                                    self.tab = Tab::Audit;
                                                    self.selected_hypothesis = 0;
                                                }
                                            },
                                        );
                                    });
                                    ui.add_space(8.0);
                                    ui.add(
                                        egui::Label::new(egui::RichText::new(&h.text).size(15.0)).wrap(),
                                    );
                                    ui.add_space(6.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(format!("{}: {}", self.t("audit.independent"), h.independent_sources));
                                        ui.label(format!("{}: {}", self.t("audit.support"), h.support));
                                        ui.label(format!("{}: {:.2}", self.t("audit.drift"), h.drift));
                                        ui.label(format!("{}: {:.2}", self.t("audit.anomaly"), h.anomaly));
                                    });
                                    if !h.contradictions.is_empty() {
                                        ui.add_space(8.0);
                                        ui.label(
                                            egui::RichText::new(self.t("audit.contradictions"))
                                                .strong()
                                                .size(13.0)
                                                .color(crate::theme::RED),
                                        );
                                        for c in &h.contradictions {
                                            ui.label(egui::RichText::new(format!("• {}", c)).size(12.5));
                                        }
                                    }
                                    if !h.missing.is_empty() {
                                        ui.add_space(8.0);
                                        ui.label(
                                            egui::RichText::new(self.t("audit.missing"))
                                                .strong()
                                                .size(13.0)
                                                .color(crate::theme::MUTED),
                                        );
                                        for m in &h.missing {
                                            ui.label(
                                                egui::RichText::new(format!("• {}", m))
                                                    .size(12.5)
                                                    .color(crate::theme::MUTED),
                                            );
                                        }
                                    }
                                });
                            }
                        }
                    });
                },
            );
        });
    }

    fn studio_to_sim(&mut self) {
        let base_text = self.studio_text.trim().to_string();
        if base_text.chars().count() < 8 {
            return;
        }
        let langs = self.langs.clone_ref();
        let now = now_ts();
        let mut corpus = crate::studio::corpus_from(&base_text, &[], now);
        for v in self.studio_variants.clone() {
            let _ = corpus.add_item(Item::new("studio-variant", "", "", &v.text, Some(now), now));
        }
        corpus.reindex(2, &langs);
        if corpus.claims.is_empty() {
            self.status = self.t("sim.need_corpus");
            return;
        }
        let d = derive(&corpus, &langs, 120);
        let spec = GraphSpec { clusters: self.clusters, per_cluster: self.per_cluster, bridges: self.bridges };
        self.sim = Some(Sim::new(self.seed, &spec, d, GameParams::default()));
        self.tab = Tab::Sim;
        if let Some(s) = &mut self.sim {
            for _ in 0..60 {
                s.step();
            }
            self.status = s.status_line();
        }
    }
}

fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn config_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("memeforge-config.json");
        }
    }
    PathBuf::from("memeforge-config.json")
}

fn install_fonts(ctx: &egui::Context) {
    // Порядок = порядок фолбэка: латиница/кириллица, затем CJK и корейский.
    let candidates: [(&str, u32); 8] = [
        ("C:/Windows/Fonts/segoeui.ttf", 0),
        ("C:/Windows/Fonts/msyh.ttc", 0),
        ("C:/Windows/Fonts/simsun.ttc", 0),
        ("C:/Windows/Fonts/malgun.ttf", 0),
        ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0),
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 0),
        ("/System/Library/Fonts/Supplemental/Arial Unicode.ttf", 0),
        ("/System/Library/Fonts/PingFang.ttc", 0),
    ];
    let mut fonts = egui::FontDefinitions::default();
    let mut added = Vec::new();
    for (i, (path, index)) in candidates.iter().enumerate() {
        if let Ok(bytes) = std::fs::read(path) {
            let name = format!("sys-{}", i);
            let mut fd = egui::FontData::from_owned(bytes);
            fd.index = *index;
            fonts.font_data.insert(name.clone(), std::sync::Arc::new(fd));
            added.push(name);
        }
    }
    if !added.is_empty() {
        for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            let list = fonts.families.entry(fam).or_default();
            for name in &added {
                list.push(name.clone());
            }
        }
        ctx.set_fonts(fonts);
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frames = self.frames.wrapping_add(1);
        if self.frames == 1 {
            let diag = format!(
                "available={:?} screen_rect={:?} ppp={} monitor={:?} inner={:?}\n",
                ctx.available_rect(),
                ctx.screen_rect(),
                ctx.pixels_per_point(),
                ctx.input(|i| i.viewport().monitor_size),
                ctx.input(|i| i.viewport().inner_rect)
            );
            let _ = std::fs::write(std::env::temp_dir().join("memeforge-startup.log"), diag);
        }
        self.poll_collect(ctx);
        self.poll_ai(ctx);
        self.poll_audit(ctx);
        self.poll_test(ctx);
        self.poll_studio(ctx);

        if self.playing {
            if let Some(sim) = &mut self.sim {
                let ticks = (self.speed * ctx.input(|i| i.stable_dt)).round().max(1.0) as usize;
                for _ in 0..ticks.min(32) {
                    sim.step();
                }
                self.status = sim.status_line();
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(33));
        }

        egui::SidePanel::left("nav")
            .exact_width(208.0)
            .resizable(false)
            .frame(egui::Frame::none().fill(crate::theme::PANEL).inner_margin(egui::Margin::symmetric(14, 16)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("◆").size(22.0).color(crate::theme::GOLD));
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new("MEMEFORGE")
                                .size(15.5)
                                .strong()
                                .color(crate::theme::TEXT)
                                .extra_letter_spacing(1.6),
                        );
                        ui.label(egui::RichText::new("invariant core").size(10.0).color(crate::theme::MUTED));
                    });
                });
                ui.add_space(22.0);
                for (tab, key) in [
                    (Tab::Studio, "nav.studio"),
                    (Tab::Collect, "nav.collect"),
                    (Tab::Corpus, "nav.corpus"),
                    (Tab::Sim, "nav.sim"),
                    (Tab::Audit, "nav.audit"),
                    (Tab::Settings, "nav.settings"),
                ] {
                    let selected = self.tab == tab;
                    let label = format!("   {}", self.t(key));
                    let text = egui::RichText::new(label)
                        .size(15.0)
                        .color(if selected { crate::theme::GOLD } else { crate::theme::TEXT });
                    let btn = egui::Button::new(text)
                        .fill(if selected { egui::Color32::from_rgb(27, 31, 40) } else { egui::Color32::TRANSPARENT })
                        .stroke(if selected {
                            egui::Stroke::new(1.0, crate::theme::GOLD.gamma_multiply(0.45))
                        } else {
                            egui::Stroke::NONE
                        })
                        .min_size(egui::vec2(178.0, 38.0));
                    if ui.add(btn).clicked() {
                        self.tab = tab;
                    }
                    ui.add_space(2.0);
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "v{} · {}",
                            env!("CARGO_PKG_VERSION"),
                            if self.cfg.llm.enabled { "AI ON" } else { "AI OFF" }
                        ))
                        .size(10.0)
                        .color(crate::theme::MUTED),
                    );
                    ui.separator();
                    ui.label(egui::RichText::new(&self.status).size(10.5).color(crate::theme::MUTED));
                });
            });

        egui::TopBottomPanel::top("head")
            .frame(egui::Frame::none().fill(crate::theme::BG).inner_margin(egui::Margin::symmetric(20, 10)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(self.tab_name())
                            .size(12.0)
                            .color(crate::theme::MUTED)
                            .extra_letter_spacing(1.2),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::ComboBox::from_id_salt("ui_lang")
                            .selected_text(self.cfg.ui_lang.clone())
                            .width(64.0)
                            .show_ui(ui, |ui| {
                                for code in self.langs.ui_codes() {
                                    if ui.selectable_label(self.cfg.ui_lang == code, &code).clicked() {
                                        self.cfg.ui_lang = code.clone();
                                        self.langs.set_ui(&code);
                                        self.save_cfg();
                                    }
                                }
                            });
                        ui.label(
                            egui::RichText::new(format!(
                                "{} {} · {} {}",
                                self.t("corpus.items"),
                                self.corpus.items.len(),
                                self.t("corpus.claims"),
                                self.corpus.claims.len()
                            ))
                            .size(11.5)
                            .color(crate::theme::MUTED),
                        );
                    });
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            // фон на всю область: внутренние панели не всегда закрашивают низ окна
            ui.painter().rect_filled(ui.max_rect(), 0.0, ui.visuals().panel_fill);
            match self.tab {
            Tab::Studio => self.ui_studio(ui),
            Tab::Collect => self.ui_collect(ui),
            Tab::Corpus => self.ui_corpus(ui),
            Tab::Sim => self.ui_sim(ui),
            Tab::Audit => self.ui_audit(ui),
            Tab::Settings => self.ui_settings(ui),
            }
        });
    }
}

impl App {
    fn ui_collect(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.heading(self.t("collect.title"));
        ui.label(egui::RichText::new(self.t("collect.subtitle")).weak());
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.label(self.t("collect.query"));
            let qhint = self.t("collect.query_hint");
            ui.add(egui::TextEdit::singleline(&mut self.query_input).hint_text(qhint).desired_width(320.0));
            if ui.button(self.t("collect.add_query_feed")).clicked() && !self.query_input.trim().is_empty() {
                let url = ingest::google_news_url(self.query_input.trim(), "ru");
                if !self.cfg.feeds.contains(&url) {
                    self.cfg.feeds.push(url.clone());
                    self.save_cfg();
                    self.push_log(format!("Добавлена лента по запросу: {}", self.query_input));
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(self.t("collect.feed"));
            let fhint = self.t("collect.feed_hint");
            ui.add(egui::TextEdit::singleline(&mut self.feed_input).hint_text(fhint).desired_width(420.0));
            if ui.button(self.t("collect.add_feed")).clicked() {
                let u = self.feed_input.trim().to_string();
                if !u.is_empty() && !self.cfg.feeds.contains(&u) {
                    self.cfg.feeds.push(u);
                    self.feed_input.clear();
                    self.save_cfg();
                }
            }
        });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let label = if self.collecting { self.t("collect.fetching") } else { self.t("collect.fetch") };
            if ui.add_enabled(!self.collecting, egui::Button::new(egui::RichText::new(label).strong()).min_size(egui::vec2(150.0, 40.0))).clicked() {
                let feeds = self.cfg.feeds.clone();
                self.start_collect(feeds);
            }
            if ui.button(self.t("collect.sample")).clicked() {
                self.corpus = crate::demo::demo_corpus();
                self.reindex();
                self.push_log("Загружен демонстрационный набор (синтетика, 10 элементов, 3 языка).");
            }
            if ui.button(self.t("collect.import_file")).clicked() {
                if let Some(path) = rfd_pick_file() {
                    match ingest::load_file(std::path::Path::new(&path), "local", now_ts()) {
                        Ok(items) => {
                            let mut n = 0;
                            for it in items {
                                if self.corpus.add_item(it) {
                                    n += 1;
                                }
                            }
                            self.push_log(format!("Импорт {}: +{}", path, n));
                            if n > 0 {
                                self.reindex();
                            }
                        }
                        Err(e) => self.push_log(format!("✕ {}", e)),
                    }
                }
            }
            if ui.button(self.t("collect.clear")).clicked() {
                self.corpus = Corpus::default();
                self.sim = None;
                self.report = None;
                self.push_log("Корпус очищен.");
            }
        });

        if self.collecting {
            let d = self.fetch_done.load(Ordering::Relaxed);
            let t = self.fetch_total.load(Ordering::Relaxed).max(1);
            ui.add(egui::ProgressBar::new(d as f32 / t as f32).text(format!("{}/{}", d, t)));
        }

        ui.add_space(8.0);
        ui.separator();
        ui.label(egui::RichText::new(self.t("collect.sources")).strong());
        let feeds = self.cfg.feeds.clone();
        let mut remove: Option<usize> = None;
        egui::ScrollArea::vertical().max_height(150.0).id_salt("feeds").show(ui, |ui| {
            for (i, f) in feeds.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("✕").clicked() {
                        remove = Some(i);
                    }
                    ui.label(egui::RichText::new(f).monospace().size(12.5));
                });
            }
        });
        if let Some(i) = remove {
            self.cfg.feeds.remove(i);
            self.save_cfg();
        }

        ui.add_space(8.0);
        ui.label(egui::RichText::new(self.t("collect.log")).strong());
        egui::ScrollArea::vertical().max_height(ui.available_height() - 20.0).stick_to_bottom(true).id_salt("log").show(ui, |ui| {
            for l in &self.log {
                ui.label(egui::RichText::new(l).size(13.0));
            }
        });
    }

    fn ui_corpus(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.heading(self.t("corpus.title"));
        ui.label(egui::RichText::new(self.t("corpus.subtitle")).weak());
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{}: {}", self.t("corpus.items"), self.corpus.items.len()));
            ui.label(format!("{}: {}", self.t("corpus.claims"), self.corpus.claims.len()));
            ui.label(format!("{}: {}", self.t("corpus.entities"), self.corpus.entities.len()));
            ui.label(format!("{}: {}", self.t("corpus.sources"), self.corpus.source_ids().len()));
            ui.separator();
            ui.label(self.t("sim.clusters"));
            ui.add(egui::DragValue::new(&mut self.k_topics).range(1..=12));
            if ui.button(self.t("corpus.reindex")).clicked() {
                self.reindex();
            }
            let ai_label = if self.ai_running { self.t("audit.running") } else { "ИИ-анализ".to_string() };
            if ui.add_enabled(!self.ai_running, egui::Button::new(ai_label)).clicked() {
                self.start_ai();
            }
            if ui.button(self.t("audit.run")).clicked() {
                self.start_audit();
            }
        });
        if self.ai_running {
            let d = self.ai_progress.load(Ordering::Relaxed);
            let t = self.ai_total.load(Ordering::Relaxed).max(1);
            ui.add(egui::ProgressBar::new(d as f32 / t as f32).text(format!("AI {}/{}", d, t)));
        }
        if self.corpus.items.is_empty() {
            ui.add_space(16.0);
            ui.label(egui::RichText::new(self.t("corpus.empty")).size(17.0));
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(self.t("corpus.search"));
            ui.add(egui::TextEdit::singleline(&mut self.filter).desired_width(200.0));
        });
        ui.add_space(2.0);

        egui::SidePanel::left("corpus_side")
            .resizable(true)
            .default_width(250.0)
            .width_range(190.0..=360.0)
            .show_inside(ui, |ui| {
                ui.label(egui::RichText::new(self.t("corpus.topics")).strong());
                let topics = self.corpus.topics.clone();
                egui::ScrollArea::vertical().id_salt("topics").max_height(150.0).show(ui, |ui| {
                    for (i, t) in topics.iter().enumerate() {
                        let label = format!("{}  ({})", t.label, t.item_ids.len());
                        if ui.selectable_label(self.selected_topic == i, label).clicked() {
                            self.selected_topic = i;
                        }
                    }
                });
                ui.add_space(6.0);
                ui.separator();
                ui.label(egui::RichText::new(self.t("corpus.entities")).strong());
                let mut ents: Vec<&crate::corpus::Entity> = self.corpus.entities.values().collect();
                ents.sort_by(|a, b| b.count.cmp(&a.count));
                egui::ScrollArea::vertical().id_salt("ents").show(ui, |ui| {
                    for e in ents.iter().take(150) {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(&e.surface).size(12.5));
                            ui.label(egui::RichText::new(format!("×{} · {}", e.count, e.kind.label())).weak().size(10.5));
                        });
                    }
                });
            });

        egui::CentralPanel::default().show_inside(ui, |ui| {
            ui.label(egui::RichText::new(self.t("corpus.claims")).strong());
            let q = self.filter.to_lowercase();
            let claims: Vec<Claim> = self
                .corpus
                .claims
                .iter()
                .filter(|c| q.is_empty() || c.text.to_lowercase().contains(&q))
                .take(300)
                .cloned()
                .collect();
            egui::ScrollArea::vertical().id_salt("claims").show(ui, |ui| {
                for c in &claims {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(&c.source_id).weak().size(11.0));
                        ui.label(egui::RichText::new(format!("{} {}", c.facts.len(), self.t("corpus.facts"))).weak().size(11.0));
                        ui.label(egui::RichText::new(format!("emo {:.2}", c.emotional)).weak().size(11.0));
                        ui.label(egui::RichText::new(format!("tpl {:.2}", c.template)).weak().size(11.0));
                        ui.label(egui::RichText::new(format!("{} {}", self.t("corpus.lang"), c.lang)).weak().size(11.0));
                    });
                    ui.add(egui::Label::new(egui::RichText::new(&c.text).size(14.5)).wrap());
                    ui.separator();
                }
            });
        });
    }

    fn ui_sim(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.heading(self.t("sim.title"));
        ui.label(egui::RichText::new(self.t("sim.subtitle")).weak());
        ui.add_space(4.0);

        if self.sim.is_none() {
            ui.horizontal_wrapped(|ui| {
                ui.label(self.t("sim.seed"));
                ui.add(egui::DragValue::new(&mut self.seed));
                ui.label(self.t("sim.clusters"));
                ui.add(egui::DragValue::new(&mut self.clusters).range(1..=6));
                ui.label("agents/cluster");
                ui.add(egui::DragValue::new(&mut self.per_cluster).range(3..=40));
                ui.label(self.t("sim.bridges"));
                ui.add(egui::DragValue::new(&mut self.bridges).range(0..=3));
                if ui.button(self.t("sim.rebuild")).clicked() {
                    self.build_sim();
                }
            });
            ui.add_space(8.0);
            ui.label(egui::RichText::new(self.t("sim.need_corpus")).weak());
            return;
        }

        ui.horizontal_wrapped(|ui| {
            if ui.button(if self.playing { self.t("sim.pause") } else { self.t("sim.play") }).clicked() {
                self.playing = !self.playing;
            }
            if ui.button(self.t("sim.step")).clicked() {
                if let Some(s) = &mut self.sim {
                    s.step();
                    self.status = s.status_line();
                }
            }
            ui.label(self.t("sim.speed"));
            ui.add(egui::Slider::new(&mut self.speed, 1.0..=60.0).show_value(false));
            if ui.button(self.t("sim.branch")).clicked() {
                if let Some(s) = &self.sim {
                    let b = s.branch(self.seed ^ 0xBEEF);
                    self.sim = Some(b);
                    self.push_log("Ветвление сценария создано.");
                }
            }
            if ui.button(self.t("sim.rewind")).clicked() {
                if let Some(s) = &mut self.sim {
                    let target = s.tick.saturating_sub(50);
                    let t = s.rewind(target);
                    self.push_log(format!("Откат к тику {}", t));
                }
            }
            if ui.button(self.t("sim.rebuild")).clicked() {
                self.build_sim();
            }
            if ui.button(self.t("sim.export_capsule")).clicked() {
                self.export_capsule();
            }
            ui.separator();
            ui.label(egui::RichText::new(self.sim.as_ref().map(|s| s.status_line()).unwrap_or_default()).size(12.0).weak());
        });

        egui::TopBottomPanel::bottom("sim_trace")
            .resizable(true)
            .default_height(150.0)
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(self.t("sim.trace")).strong());
                    ui.separator();
                    ui.label(egui::RichText::new(self.t("sim.snapshots")).strong());
                });
                let mut rewind_to: Option<u64> = None;
                if let Some(sim) = &self.sim {
                    ui.horizontal_wrapped(|ui| {
                        for snap in sim.snapshots.iter().rev().take(12) {
                            if ui.small_button(format!("⟲ {}", snap.tick)).on_hover_text(&snap.label).clicked() {
                                rewind_to = Some(snap.tick);
                            }
                        }
                    });
                }
                if let Some(t) = rewind_to {
                    let (at, line) = if let Some(sim) = &mut self.sim {
                        let at = sim.rewind(t);
                        (at, sim.status_line())
                    } else {
                        (t, String::new())
                    };
                    self.push_log(format!("Откат к тику {}", at));
                    self.status = line;
                }
                egui::ScrollArea::vertical().id_salt("trace").auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
                    ui.set_max_width(ui.available_width());
                    if let Some(sim) = &self.sim {
                        for e in sim.events.iter().rev().take(200) {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(egui::RichText::new(format!("{:>5}", e.tick)).monospace().size(11.0).weak());
                                ui.label(egui::RichText::new(e.kind.label()).size(11.0).color(event_color(e.kind)));
                                if let Some(mu) = e.mu {
                                    ui.label(egui::RichText::new(format!("μ={:.2}", mu)).size(11.0).weak());
                                }
                                ui.add(egui::Label::new(egui::RichText::new(&e.detail).size(11.5)).wrap());
                            });
                        }
                    }
                });
            });

        egui::SidePanel::right("sim_metrics")
            .resizable(true)
            .default_width(330.0)
            .width_range(260.0..=460.0)
            .show_inside(ui, |ui| {
                if let Some(sim) = &self.sim {
                    let m = sim.last();
                    ui.label(egui::RichText::new(self.t("sim.metrics")).strong());
                    let series = &sim.series;
                    spark(ui, "R_m", series.iter().map(|p| p.r_m).collect(), egui::Color32::from_rgb(120, 200, 160));
                    spark(ui, "μ_m", series.iter().map(|p| p.mu_m).collect(), egui::Color32::from_rgb(220, 180, 100));
                    spark(ui, "Cφ", series.iter().map(|p| p.c_phi).collect(), egui::Color32::from_rgb(120, 160, 230));
                    spark(ui, "Δs", series.iter().map(|p| p.delta_s).collect(), egui::Color32::from_rgb(220, 120, 140));
                    spark(ui, "H_c", series.iter().map(|p| p.h_c).collect(), egui::Color32::from_rgb(160, 140, 220));
                    ui.label(egui::RichText::new(format!(
                        "R {:.3} · μ {:.3}\nCφ {:.2} · Δs {:.2} · H {:.2}",
                        m.r_m, m.mu_m, m.c_phi, m.delta_s, m.h_c
                    )).monospace().size(12.0));
                    ui.add_space(6.0);
                    ui.separator();
                    ui.label(egui::RichText::new(self.t("sim.game")).strong());
                    let g = &sim.game;
                    egui::Grid::new("gamegrid").striped(true).min_col_width(48.0).show(ui, |ui| {
                        ui.label("");
                        for a in crate::game::Action::ALL {
                            ui.label(egui::RichText::new(a.label()).size(10.5).weak());
                        }
                        ui.end_row();
                        for (i, a) in crate::game::Action::ALL.iter().enumerate() {
                            ui.label(egui::RichText::new(a.label()).size(10.5));
                            for j in 0..4 {
                                ui.label(egui::RichText::new(format!("{:.2}", g.matrix[i][j])).monospace().size(10.5));
                            }
                            ui.end_row();
                        }
                    });
                    ui.label(egui::RichText::new(format!(
                        "{} · {:.2} · {:.3}",
                        g.dominant.label(), g.fractions[g.dominant as usize], g.mean_payoff
                    )).size(11.5));
                    ui.add_space(6.0);
                    ui.separator();
                    ui.label(egui::RichText::new(self.t("sim.memes")).strong());
                    egui::ScrollArea::vertical().id_salt("units").show(ui, |ui| {
                        let mut order: Vec<usize> = (0..sim.units.len()).collect();
                        order.sort_by(|a, b| sim.units[*b].generation.cmp(&sim.units[*a].generation).then(sim.units[*a].id.cmp(&sim.units[*b].id)));
                        for idx in order.into_iter().take(80) {
                            let u = &sim.units[idx];
                            let label = format!("g{} · {}", u.generation, u.text().chars().take(44).collect::<String>());
                            if ui.selectable_label(self.selected_unit == Some(idx), egui::RichText::new(label).size(11.5)).clicked() {
                                self.selected_unit = Some(idx);
                            }
                        }
                    });
                }
            });

        egui::CentralPanel::default().show_inside(ui, |ui| {
            let (rect, resp) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 8.0, egui::Color32::from_rgb(16, 18, 24));
            if let Some(sim) = &self.sim {
                let to_screen = |p: [f32; 2]| -> egui::Pos2 {
                    egui::pos2(rect.left() + 10.0 + p[0] * (rect.width() - 20.0), rect.top() + 10.0 + p[1] * (rect.height() - 20.0))
                };
                for ch in &sim.graph.channels {
                    let a = sim.graph.agents[ch.from].pos;
                    let b = sim.graph.agents[ch.to].pos;
                    let col = match ch.kind {
                        crate::sim::ChannelKind::Direct => egui::Color32::from_rgba_unmultiplied(90, 110, 140, 70),
                        crate::sim::ChannelKind::Group => egui::Color32::from_rgba_unmultiplied(90, 140, 120, 60),
                        crate::sim::ChannelKind::Algorithmic => egui::Color32::from_rgba_unmultiplied(180, 140, 70, 80),
                        crate::sim::ChannelKind::Archive => egui::Color32::from_rgba_unmultiplied(120, 120, 200, 60),
                    };
                    painter.line_segment([to_screen(a), to_screen(b)], egui::Stroke::new(1.0_f32, col));
                }
                for (i, ag) in sim.graph.agents.iter().enumerate() {
                    let c = to_screen(ag.pos);
                    let carries = sim.carries.get(i).map(|c| c.len()).unwrap_or(0);
                    let r = 3.0 + (carries as f32).sqrt() * 1.6;
                    painter.circle_filled(c, r, role_color(ag.role));
                    if self.selected_agent == Some(i) {
                        painter.circle_stroke(c, r + 3.0, egui::Stroke::new(1.5_f32, egui::Color32::WHITE));
                    }
                }
                if resp.clicked() {
                    if let Some(pos) = resp.interact_pointer_pos() {
                        let mut best: Option<(usize, f32)> = None;
                        for (i, ag) in sim.graph.agents.iter().enumerate() {
                            let p = to_screen(ag.pos);
                            let d = p.distance(pos);
                            if d < 14.0 && best.map(|(_, bd)| d < bd).unwrap_or(true) {
                                best = Some((i, d));
                            }
                        }
                        self.selected_agent = best.map(|(i, _)| i);
                    }
                }
                painter.text(
                    rect.left_bottom() + egui::vec2(10.0, -20.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("tick {} · agents {} · edges {}", sim.tick, sim.graph.agents.len(), sim.graph.channels.len()),
                    egui::FontId::monospace(12.0),
                    egui::Color32::from_gray(150),
                );
            }
        });
    }

    fn ui_audit(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.heading(self.t("audit.title"));
        ui.label(egui::RichText::new(self.t("audit.subtitle")).weak());
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let label = if self.audit_running { self.t("audit.running") } else { self.t("audit.run") };
            if ui.add_enabled(!self.audit_running, egui::Button::new(label).min_size(egui::vec2(150.0, 36.0))).clicked() {
                self.start_audit();
            }
            if self.report.is_some() && ui.button(self.t("audit.export")).clicked() {
                self.export_report();
            }
            if let Some(r) = &self.report {
                ui.label(egui::RichText::new(format!(
                    "{} {} · {} {} · {}",
                    self.t("audit.hypotheses"), r.hypotheses.len(),
                    self.t("corpus.sources"), r.sources,
                    r.note
                )).weak().size(12.0));
            }
        });
        let Some(report) = &self.report else {
            ui.add_space(16.0);
            ui.label(egui::RichText::new(self.t("audit.none")).weak());
            return;
        };
        if report.hypotheses.is_empty() {
            ui.label(self.t("audit.none"));
            return;
        }
        let hyps: Vec<crate::invariant::Hypothesis> = report.hypotheses.clone();
        let sel = self.selected_hypothesis.min(hyps.len() - 1);

        egui::SidePanel::left("audit_side")
            .resizable(true)
            .default_width(380.0)
            .width_range(260.0..=560.0)
            .show_inside(ui, |ui| {
                ui.label(egui::RichText::new(self.t("audit.hypotheses")).strong());
                egui::ScrollArea::vertical().id_salt("hyps").show(ui, |ui| {
                    for (i, h) in hyps.iter().enumerate() {
                        let col = egui::Color32::from_rgb(h.status.color()[0], h.status.color()[1], h.status.color()[2]);
                        ui.horizontal_wrapped(|ui| {
                            ui.colored_label(col, "●");
                            let text = format!("{:.2} {}", h.confidence, h.text.chars().take(46).collect::<String>());
                            if ui.selectable_label(sel == i, egui::RichText::new(text).size(12.5)).clicked() {
                                self.selected_hypothesis = i;
                            }
                        });
                        ui.label(egui::RichText::new(format!("{} · src {}", h.status.label(), h.independent_sources)).weak().size(10.5));
                        ui.separator();
                    }
                });
            });

        egui::CentralPanel::default().show_inside(ui, |ui| {
            let h = &hyps[sel];
            let col = egui::Color32::from_rgb(h.status.color()[0], h.status.color()[1], h.status.color()[2]);
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(col, egui::RichText::new(h.status.label()).strong().size(17.0));
                ui.label(egui::RichText::new(format!("{:.0}%  [{:.2}; {:.2}]", h.confidence * 100.0, h.ci.0, h.ci.1)).size(12.5));
            });
            ui.add(egui::ProgressBar::new(h.confidence).desired_width(300.0));
            ui.add_space(4.0);
            ui.add(egui::Label::new(egui::RichText::new(&h.text).size(14.5)).wrap());
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(format!("{}: {}", self.t("audit.independent"), h.independent_sources)).size(11.5));
                ui.label(egui::RichText::new(format!("{}: {}", self.t("audit.support"), h.support)).size(11.5));
                ui.label(egui::RichText::new(format!("{}: {:.2}", self.t("audit.drift"), h.drift)).size(11.5));
                ui.label(egui::RichText::new(format!("{}: {:.2}", self.t("audit.anomaly"), h.anomaly)).size(11.5));
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt("report").show(ui, |ui| {
                section(ui, &self.t("audit.invariants"), h.invariants.iter().map(|f| format!("{} {} = {}", f.kind.label(), f.key, f.value)).collect());
                section(ui, &self.t("audit.contradictions"), h.contradictions.clone());
                section(ui, &self.t("audit.attacks"), h.falsifier.clone().into_iter().chain(h.attacks_text()).collect());
                section(ui, "verifier", h.verifier.clone());
                section(ui, &self.t("audit.missing"), h.missing.clone());
            });
        });
    }

    fn ui_settings(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.heading(self.t("settings.title"));
        ui.add_space(4.0);
        ui.label(egui::RichText::new(self.t("settings.ai")).strong());
        ui.label(egui::RichText::new(self.t("settings.ai_hint")).weak().size(12.0));
        ui.add_space(4.0);
        egui::Grid::new("llmcfg").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label(self.t("settings.endpoint"));
            ui.add(egui::TextEdit::singleline(&mut self.cfg.llm.base_url).desired_width(420.0));
            ui.end_row();
            ui.label(self.t("settings.model"));
            ui.add(egui::TextEdit::singleline(&mut self.cfg.llm.model).desired_width(260.0));
            ui.end_row();
            ui.label(self.t("settings.key"));
            ui.add(egui::TextEdit::singleline(&mut self.cfg.llm.api_key).password(true).desired_width(420.0));
            ui.end_row();
            ui.label(self.t("settings.json_mode"));
            ui.checkbox(&mut self.cfg.llm.json_mode, "");
            ui.end_row();
            ui.label(self.t("settings.enable_ai"));
            ui.checkbox(&mut self.cfg.llm.enabled, "");
            ui.end_row();
            ui.label("max items");
            ui.add(egui::DragValue::new(&mut self.cfg.llm.max_items).range(1..=200));
            ui.end_row();
            ui.label(self.t("settings.ui_lang"));
            let mut lang = self.cfg.ui_lang.clone();
            egui::ComboBox::from_id_salt("setlang").selected_text(lang.clone()).show_ui(ui, |ui| {
                for code in self.langs.ui_codes() {
                    ui.selectable_value(&mut lang, code.clone(), code);
                }
            });
            if lang != self.cfg.ui_lang {
                self.cfg.ui_lang = lang;
                self.langs.set_ui(&self.cfg.ui_lang);
            }
            ui.end_row();
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(self.t("settings.test")).clicked() {
                self.test_llm();
            }
            if ui.button("Сохранить").clicked() {
                self.save_cfg();
                self.push_log(self.t("settings.saved"));
            }
        });
        ui.add_space(12.0);
        ui.separator();
        ui.label(egui::RichText::new(self.t("settings.about")).strong());
        ui.label(egui::RichText::new(self.t("settings.repro")).weak().size(12.5));
        ui.label(
            egui::RichText::new(format!(
                "Языковых паков: {} · сцена: {} · язык анализа: {}",
                self.langs.packs.len(),
                self.langs.packs.iter().map(|p| p.script.clone()).collect::<Vec<_>>().join(", "),
                self.langs.ui_code
            ))
            .weak()
            .size(12.0),
        );
        ui.add_space(8.0);
        ui.label(egui::RichText::new(self.t("collect.log")).strong());
        egui::ScrollArea::vertical().max_height(180.0).id_salt("log2").stick_to_bottom(true).show(ui, |ui| {
            for l in self.log.iter().rev().take(40).rev() {
                ui.label(egui::RichText::new(l).size(12.0));
            }
        });
    }
}

impl crate::invariant::Hypothesis {
    fn attacks_text(&self) -> Vec<String> {
        let mut v = Vec::new();
        if !self.contradictions.is_empty() {
            v.push(format!("противоречие: {}", self.contradictions[0]));
        }
        if self.independent_sources <= 1 && self.support > 1 {
            v.push("каскад: все тексты сходятся к одному источнику".into());
        }
        if self.anomaly > 0.5 {
            v.push(format!("аномалия {:.2}: шаблонность/синхронность", self.anomaly));
        }
        if self.drift > 0.4 {
            v.push(format!("дрейф {:.2}", self.drift));
        }
        v
    }
}

fn section(ui: &mut egui::Ui, title: &str, items: Vec<String>) {
    ui.label(egui::RichText::new(title).strong().size(13.5));
    if items.is_empty() {
        ui.label(egui::RichText::new("—").weak().size(12.5));
    } else {
        for it in items {
            ui.label(egui::RichText::new(format!("• {}", it)).size(12.5));
        }
    }
    ui.add_space(4.0);
}

fn role_color(r: crate::sim::Role) -> egui::Color32 {
    match r {
        crate::sim::Role::Generator => egui::Color32::from_rgb(240, 170, 70),
        crate::sim::Role::Relay => egui::Color32::from_rgb(110, 180, 230),
        crate::sim::Role::Bridge => egui::Color32::from_rgb(180, 140, 240),
        crate::sim::Role::Skeptic => egui::Color32::from_rgb(220, 110, 110),
        crate::sim::Role::Aggregator => egui::Color32::from_rgb(120, 200, 150),
        crate::sim::Role::Arbiter => egui::Color32::from_rgb(210, 210, 210),
    }
}

fn spark(ui: &mut egui::Ui, label: &str, data: Vec<f32>, color: egui::Color32) {
    let w = ui.available_width().min(360.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 34.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, egui::Color32::from_rgb(22, 24, 30));
    if data.len() >= 2 {
        let max = data.iter().cloned().fold(0.0f32, f32::max).max(1e-4);
        let n = data.len();
        let pts: Vec<egui::Pos2> = data
            .iter()
            .enumerate()
            .map(|(i, v)| {
                egui::pos2(
                    rect.left() + 4.0 + (i as f32 / (n - 1) as f32) * (rect.width() - 44.0),
                    rect.bottom() - 4.0 - (v / max) * (rect.height() - 8.0),
                )
            })
            .collect();
        painter.add(egui::Shape::line(pts, egui::Stroke::new(1.5_f32, color)));
        painter.text(
            rect.right_center() + egui::vec2(-38.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            format!("{:.2}", data[n - 1]),
            egui::FontId::monospace(11.0),
            color,
        );
    }
    painter.text(
        rect.left_top() + egui::vec2(6.0, 3.0),
        egui::Align2::LEFT_TOP,
        label,
        egui::FontId::monospace(11.0),
        egui::Color32::from_gray(150),
    );
}

/// Кроссплатформенный выбор файла: на Windows используем диалог через PowerShell,
/// на других ОС — путь вводится вручную в окне. Без внешних крейтов.
fn rfd_pick_file() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        let script = r#"Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Filter = 'Все файлы|*.*'; if ($d.ShowDialog() -eq 'OK') { Write-Output $d.FileName }"#;
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-STA", "-Command", script])
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        // на Linux/macOS главное окно не блокируем: путь можно вставить в поле источника
        None
    }
}

pub fn run(assets: PathBuf, demo: bool, tab: Tab) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 680.0])
            .with_min_inner_size([760.0, 520.0])
            .with_title("MemeForge Studio"),
        ..Default::default()
    };
    eframe::run_native(
        "MemeForge Studio",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, assets.clone(), demo, tab)))),
    )
}

impl Langs {
    pub fn clone_ref(&self) -> Langs {
        Langs::load(&self.assets_dir)
    }
}
