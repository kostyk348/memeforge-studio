//! MEMEFORGE: граф агентов и каналов, пошаговая симуляция распространения юнитов,
//! телеметрия, снапшоты/откат/ветвление, капсула состояния.
//!
//! Юниты и их лексика приходят из корпуса (`derive`), осей дрейфа — из аспектов темы.
//! Жёсткие бюджеты: агентов ≤ 4000, юнитов ≤ 3000, носителей ≤ 8 на агента,
//! событий ≤ 6000, снапшотов ≤ 40. Сложность шага O(носители × исходящая степень).

use serde::{Deserialize, Serialize};

use crate::capsule::{hash_u64, Capsule, Payload, Producer, TraceEntry};
use crate::derive::Derived;
use crate::game::{self, GameParams, GameReport};
use crate::meme::{MemeUnit, Operator};
use crate::metrics;
use crate::rng::Rng;

pub const MAX_MEMES: usize = 3000;
pub const MAX_CARRY: usize = 8;
pub const MAX_EVENTS: usize = 6000;
pub const MAX_SNAPSHOTS: usize = 40;
pub const WINDOW: u64 = 20;
pub const SNAP_EVERY: u64 = 10;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Generator,
    Relay,
    Bridge,
    Skeptic,
    Aggregator,
    Arbiter,
}

impl Role {
    pub const ALL: [Role; 6] = [Role::Generator, Role::Relay, Role::Bridge, Role::Skeptic, Role::Aggregator, Role::Arbiter];

    pub fn label(&self) -> &'static str {
        match self {
            Role::Generator => "generator",
            Role::Relay => "relay",
            Role::Bridge => "bridge",
            Role::Skeptic => "skeptic",
            Role::Aggregator => "aggregator",
            Role::Arbiter => "arbiter",
        }
    }

    pub fn relay_factor(&self) -> f32 {
        match self {
            Role::Generator => 1.15,
            Role::Relay => 1.0,
            Role::Bridge => 0.95,
            Role::Skeptic => 0.35,
            Role::Aggregator => 0.75,
            Role::Arbiter => 0.55,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Agent {
    pub id: String,
    pub role: Role,
    pub cluster: u32,
    pub pos: [f32; 2],
    pub trust_threshold: f32,
    pub frame_sensitivity: f32,
    pub fatigue: f32,
    pub verification: f32,
}

impl Agent {
    pub fn can_receive(&self) -> f32 {
        (1.0 - self.trust_threshold * 0.5 - self.fatigue * 0.35 + self.verification * 0.1).clamp(0.05, 1.0)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    Direct,
    Group,
    Algorithmic,
    Archive,
}

impl ChannelKind {
    pub fn label(&self) -> &'static str {
        match self {
            ChannelKind::Direct => "direct",
            ChannelKind::Group => "group",
            ChannelKind::Algorithmic => "algorithmic",
            ChannelKind::Archive => "archive",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Channel {
    pub from: usize,
    pub to: usize,
    pub capacity: f32,
    pub latency: u32,
    pub noise: f32,
    pub distortion: f32,
    pub kind: ChannelKind,
    pub trust: f32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Graph {
    pub agents: Vec<Agent>,
    pub channels: Vec<Channel>,
}

#[derive(Clone, Debug)]
pub struct GraphSpec {
    pub clusters: usize,
    pub per_cluster: usize,
    pub bridges: usize,
}

impl Default for GraphSpec {
    fn default() -> Self {
        Self { clusters: 3, per_cluster: 12, bridges: 2 }
    }
}

pub fn build_graph(spec: &GraphSpec, seed: u64) -> Graph {
    let mut rng = Rng::new(seed ^ 0x51A7_0001);
    let n_clusters = spec.clusters.clamp(1, 8);
    let per = spec.per_cluster.clamp(3, 200);
    let mut agents = Vec::new();
    let mut idx: Vec<Vec<usize>> = vec![Vec::new(); n_clusters];
    for c in 0..n_clusters {
        let ang = std::f32::consts::TAU * c as f32 / n_clusters as f32;
        let (cx, cy) = (0.5 + ang.cos() * 0.33, 0.5 + ang.sin() * 0.32);
        for k in 0..per {
            let role = match k {
                0 => Role::Generator,
                1 => Role::Bridge,
                2 => Role::Skeptic,
                3 => Role::Aggregator,
                4 => Role::Arbiter,
                _ => Role::Relay,
            };
            let (ux, uy) = rng.unit();
            let r = 0.04 + 0.09 * rng.f32();
            agents.push(Agent {
                id: format!("a{}-{}", c, k),
                role,
                cluster: c as u32,
                pos: [
                    (cx + ux * r).clamp(0.02, 0.98),
                    (cy + uy * r).clamp(0.02, 0.98),
                ],
                trust_threshold: 0.15 + rng.f32() * 0.55,
                frame_sensitivity: 0.2 + rng.f32() * 0.7,
                fatigue: 0.0,
                verification: rng.f32() * 0.8,
            });
            idx[c].push(agents.len() - 1);
        }
    }
    let mut channels = Vec::new();
    for c in 0..n_clusters {
        let nodes = idx[c].clone();
        for i in 0..nodes.len() {
            for step in 1..=2usize {
                let j = (i + step) % nodes.len();
                if i == j {
                    continue;
                }
                channels.push(Channel {
                    from: nodes[i],
                    to: nodes[j],
                    capacity: if step == 1 { 5.0 } else { 9.0 },
                    latency: step as u32,
                    noise: 0.03 + rng.f32() * 0.06,
                    distortion: 0.02 + rng.f32() * 0.05,
                    kind: if step == 1 { ChannelKind::Direct } else { ChannelKind::Group },
                    trust: 0.7 + rng.f32() * 0.3,
                });
            }
        }
    }
    for c in 0..n_clusters {
        let next = (c + 1) % n_clusters;
        for b in 0..spec.bridges.min(3) {
            let from = idx[c][(1 + b) % idx[c].len()];
            let to = idx[next][(1 + b) % idx[next].len()];
            channels.push(Channel {
                from,
                to,
                capacity: 3.0,
                latency: 3,
                noise: 0.10,
                distortion: 0.12,
                kind: ChannelKind::Algorithmic,
                trust: 0.55,
            });
        }
    }
    for c in 0..n_clusters {
        if idx[c].len() > 4 {
            channels.push(Channel {
                from: idx[c][4],
                to: idx[c][0],
                capacity: 2.0,
                latency: 6,
                noise: 0.0,
                distortion: 0.01,
                kind: ChannelKind::Archive,
                trust: 0.95,
            });
        }
    }
    Graph { agents, channels }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Transmission,
    Mutation,
    Rule,
    Game,
    Snapshot,
}

impl EventKind {
    pub fn label(&self) -> &'static str {
        match self {
            EventKind::Transmission => "transmission",
            EventKind::Mutation => "mutation",
            EventKind::Rule => "rule",
            EventKind::Game => "game",
            EventKind::Snapshot => "snapshot",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Event {
    pub tick: u64,
    pub kind: EventKind,
    pub agent: Option<usize>,
    pub meme: Option<usize>,
    pub detail: String,
    pub mu: Option<f32>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Carry {
    pub meme: usize,
    pub activation: f32,
    pub phase: f32,
    pub since: u64,
    pub sent: u32,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default)]
pub struct Totals {
    pub transmissions: u64,
    pub mutations: u64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
pub struct MetricPoint {
    pub tick: u64,
    pub r_m: f32,
    pub mu_m: f32,
    pub c_phi: f32,
    pub delta_s: f32,
    pub h_c: f32,
    pub transmissions: u32,
    pub carriers: u32,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub tick: u64,
    pub units: Vec<MemeUnit>,
    pub carries: Vec<Vec<Carry>>,
    pub rng: [u64; 4],
    pub series_len: usize,
    pub totals: Totals,
    pub label: String,
}

pub struct Sim {
    pub seed: u64,
    pub tick: u64,
    pub graph: Graph,
    pub units: Vec<MemeUnit>,
    pub lexicons: Vec<crate::meme::Lexicon>,
    pub carries: Vec<Vec<Carry>>,
    pub rng: Rng,
    pub series: Vec<MetricPoint>,
    pub events: Vec<Event>,
    pub snapshots: Vec<Snapshot>,
    pub game: GameReport,
    pub params: GameParams,
    pub totals: Totals,
    pub concept: String,
    pub aspect_bins: Vec<String>,
    pub baseline: Vec<f32>,
    pub last_mutation: Option<(String, Operator)>,
}

impl Sim {
    pub fn new(seed: u64, spec: &GraphSpec, d: Derived, params: GameParams) -> Self {
        let graph = build_graph(spec, seed);
        let mut sim = Sim {
            seed,
            tick: 0,
            carries: vec![Vec::new(); graph.agents.len()],
            graph,
            units: d.units,
            lexicons: d.lexicons,
            rng: Rng::new(seed),
            series: Vec::new(),
            events: Vec::new(),
            snapshots: Vec::new(),
            game: game::solve(&params),
            params,
            totals: Totals::default(),
            concept: d.concept,
            aspect_bins: d.aspect_bins,
            baseline: Vec::new(),
            last_mutation: None,
        };
        // инокуляция: генераторы получают по юниту (циклически)
        let gens: Vec<usize> = sim
            .graph
            .agents
            .iter()
            .enumerate()
            .filter(|(_, a)| a.role == Role::Generator)
            .map(|(i, _)| i)
            .collect();
        for (k, ai) in gens.iter().enumerate() {
            if sim.units.is_empty() {
                break;
            }
            let mi = k % sim.units.len();
            let act = sim.units[mi].fitness().max(0.3);
            sim.carries[*ai].push(Carry { meme: mi, activation: act, phase: sim.rng.f32(), since: 0, sent: 0 });
        }
        sim.baseline = sim.concept_vector();
        sim.push_metric();
        sim.snapshot("start");
        sim
    }

    /// Распределение аспектов темы по юнитам — ось Δ_s (оси выведены из корпуса).
    fn concept_vector(&self) -> Vec<f32> {
        let mut counts = vec![0u32; self.aspect_bins.len()];
        for u in &self.units {
            let hay = u.text().to_lowercase();
            for (i, b) in self.aspect_bins.iter().enumerate() {
                if hay.contains(&b.to_lowercase()) {
                    counts[i] += 1;
                }
            }
        }
        metrics::normalize(&counts)
    }

    fn event(&mut self, kind: EventKind, agent: Option<usize>, meme: Option<usize>, detail: String, mu: Option<f32>) {
        if self.events.len() >= MAX_EVENTS {
            self.events.drain(0..MAX_EVENTS / 4);
        }
        let tick = self.tick;
        self.events.push(Event { tick, kind, agent, meme, detail, mu });
    }

    pub fn snapshot(&mut self, label: &str) {
        if self.snapshots.len() >= MAX_SNAPSHOTS {
            self.snapshots.remove(0);
        }
        self.snapshots.push(Snapshot {
            tick: self.tick,
            units: self.units.clone(),
            carries: self.carries.clone(),
            rng: self.rng.state(),
            series_len: self.series.len(),
            totals: self.totals,
            label: label.to_string(),
        });
        self.event(EventKind::Snapshot, None, None, format!("snapshot {}", self.tick), None);
    }

    pub fn step(&mut self) -> usize {
        self.tick += 1;
        let n = self.graph.agents.len();
        let mut delivered = 0usize;

        for list in self.carries.iter_mut() {
            for c in list.iter_mut() {
                c.activation *= 0.988;
                c.phase = (c.phase + 0.09).fract();
            }
            list.retain(|c| c.activation > 0.02);
        }
        for a in self.graph.agents.iter_mut() {
            a.fatigue = (a.fatigue * 0.996).clamp(0.0, 1.0);
        }

        struct Intent {
            from: usize,
            to: usize,
            meme: usize,
            ch: usize,
        }
        let mut intents: Vec<Intent> = Vec::new();
        for ai in 0..n {
            if self.carries[ai].is_empty() {
                continue;
            }
            let edges: Vec<usize> = self
                .graph
                .channels
                .iter()
                .enumerate()
                .filter(|(_, c)| c.from == ai)
                .map(|(i, _)| i)
                .collect();
            for ci in 0..self.carries[ai].len() {
                let c = &self.carries[ai][ci];
                let u = &self.units[c.meme.min(self.units.len().saturating_sub(1))];
                for &ei in &edges {
                    let ch = &self.graph.channels[ei];
                    let target = &self.graph.agents[ch.to];
                    let mut p = 0.42
                        * u.fitness()
                        * c.activation
                        * ch.trust
                        * self.graph.agents[ai].role.relay_factor()
                        * target.can_receive()
                        * (1.0 - ch.noise.clamp(0.0, 0.9));
                    if u.paradox > 0.4 {
                        p *= 1.0 + target.frame_sensitivity * 0.25;
                    }
                    let load = intents.iter().filter(|i| i.ch == ei).count() as f32;
                    p *= (1.0 / (1.0 + load / ch.capacity.max(1.0))).clamp(0.15, 1.0);
                    if self.rng.chance(p.clamp(0.0, 0.95)) {
                        intents.push(Intent { from: ai, to: ch.to, meme: c.meme, ch: ei });
                    }
                }
            }
        }

        let mut per_channel = vec![0u32; self.graph.channels.len()];
        for it in intents {
            let ch = &self.graph.channels[it.ch];
            if per_channel[it.ch] as f32 >= ch.capacity {
                continue;
            }
            per_channel[it.ch] += 1;
            delivered += 1;
            let (distortion, noise) = (ch.distortion, ch.noise);
            self.deliver(it.to, it.meme, distortion, noise);
            if let Some(c) = self.carries[it.from].iter_mut().find(|c| c.meme == it.meme) {
                c.sent += 1;
            }
            self.totals.transmissions += 1;
        }

        // спонтанная генерация у генераторов — экосистема не затухает молча
        for ai in 0..n {
            if self.graph.agents[ai].role == Role::Generator
                && self.carries[ai].len() < MAX_CARRY
                && self.units.len() < MAX_MEMES
                && self.rng.chance(0.10)
            {
                if let Some(mi) = self.carries[ai].first().map(|c| c.meme).filter(|i| *i < self.units.len()) {
                    let op = Operator::ALL[self.rng.range(0, Operator::ALL.len())];
                    let lex = self.lexicons.get(mi).cloned().unwrap_or_default();
                    let children = self.units[mi].mutate(op, &mut self.rng, &lex, 1);
                    for child in children {
                        if self.units.len() >= MAX_MEMES {
                            break;
                        }
                        let id = child.short_id();
                        self.units.push(child);
                        let idx = self.units.len() - 1;
                        self.lexicons.push(lex.clone());
                        self.carries[ai].push(Carry { meme: idx, activation: 0.75, phase: self.rng.f32(), since: self.tick, sent: 0 });
                        self.totals.mutations += 1;
                        self.last_mutation = Some((id.clone(), op));
                        self.event(EventKind::Mutation, Some(ai), Some(idx), format!("{} {}", op.label(), id), Some(self.units[idx].drift_from_root));
                    }
                }
            }
        }

        self.push_metric();
        if self.tick % SNAP_EVERY == 0 {
            self.snapshot("auto");
        }
        if self.tick % 100 == 0 {
            self.game = game::solve(&self.params);
        }
        delivered
    }

    fn deliver(&mut self, to: usize, meme: usize, distortion: f32, noise: f32) {
        if to >= self.graph.agents.len() || meme >= self.units.len() {
            return;
        }
        if let Some(c) = self.carries[to].iter_mut().find(|c| c.meme == meme) {
            c.activation = (c.activation + 0.25).min(1.0);
            return;
        }
        if self.carries[to].len() >= MAX_CARRY {
            return;
        }
        self.graph.agents[to].fatigue = (self.graph.agents[to].fatigue + 0.012).min(1.0);
        let mutate_p = (distortion * 0.8 + noise * 0.3 + 0.02).clamp(0.0, 0.6);
        if self.rng.chance(mutate_p) && self.units.len() < MAX_MEMES {
            let op = Operator::ALL[self.rng.range(0, Operator::ALL.len())];
            let lex = self.lexicons.get(meme).cloned().unwrap_or_default();
            let children = self.units[meme].mutate(op, &mut self.rng, &lex, 1);
            if let Some(child) = children.into_iter().next() {
                let id = child.short_id();
                self.units.push(child);
                let idx = self.units.len() - 1;
                self.lexicons.push(lex);
                let act = (0.55 + 0.35 * self.units[idx].emotional).min(1.0);
                self.carries[to].push(Carry { meme: idx, activation: act, phase: self.rng.f32(), since: self.tick, sent: 0 });
                self.totals.mutations += 1;
                self.last_mutation = Some((id.clone(), op));
                self.event(EventKind::Mutation, Some(to), Some(idx), format!("{} {}", op.label(), id), Some(self.units[idx].drift_from_root));
                return;
            }
        }
        let act = (0.55 + 0.35 * self.units[meme].emotional).min(1.0);
        self.carries[to].push(Carry { meme, activation: act, phase: self.rng.f32(), since: self.tick, sent: 0 });
        let short = self.units[meme].short_id();
        self.event(EventKind::Transmission, Some(to), Some(meme), format!("recv {}", short), None);
    }

    fn push_metric(&mut self) {
        let from = self.tick.saturating_sub(WINDOW);
        let mu_from = self.tick.saturating_sub(WINDOW * 5);
        let mut transmissions = 0u32;
        let mut mu_sum = 0.0f32;
        let mut mu_n = 0u32;
        for e in self.events.iter().filter(|e| e.tick > mu_from) {
            match e.kind {
                EventKind::Transmission if e.tick > from => transmissions += 1,
                EventKind::Mutation => {
                    if let Some(mu) = e.mu {
                        mu_sum += mu;
                        mu_n += 1;
                    }
                }
                _ => {}
            }
        }
        let carriers: usize = self.carries.iter().map(|c| c.len()).sum();
        let avg_carriers = (carriers as f32 / self.graph.agents.len().max(1) as f32).max(0.01);
        let span = self.tick.max(1).min(WINDOW) as f32;
        let r_m = transmissions as f32 / (avg_carriers * span).max(1.0);
        let mu_m = if mu_n > 0 { mu_sum / mu_n as f32 } else { 0.0 };
        let phases: Vec<(f32, f32)> = self
            .carries
            .iter()
            .flat_map(|l| l.iter().map(|c| (c.phase * std::f32::consts::TAU, c.activation)))
            .collect();
        let c_phi = metrics::order_parameter(&phases);
        let mut fam_counts = vec![0usize; 8];
        for list in &self.carries {
            for c in list {
                let fam = &self.units[c.meme.min(self.units.len().saturating_sub(1))].family;
                fam_counts[(hash_u64(fam) % 8) as usize] += 1;
            }
        }
        let h_c = metrics::normalized_entropy(&fam_counts);
        let delta_s = if self.tick % 5 == 1 || self.series.is_empty() {
            metrics::drift(&self.baseline, &self.concept_vector())
        } else {
            self.series.last().map(|p| p.delta_s).unwrap_or(0.0)
        };
        self.series.push(MetricPoint {
            tick: self.tick,
            r_m,
            mu_m,
            c_phi,
            delta_s,
            h_c,
            transmissions,
            carriers: carriers as u32,
        });
        if self.series.len() > 2000 {
            self.series.remove(0);
        }
    }

    pub fn last(&self) -> MetricPoint {
        *self.series.last().unwrap_or(&MetricPoint {
            tick: self.tick,
            r_m: 0.0,
            mu_m: 0.0,
            c_phi: 0.0,
            delta_s: 0.0,
            h_c: 0.0,
            transmissions: 0,
            carriers: 0,
        })
    }

    pub fn rewind(&mut self, tick: u64) -> u64 {
        let snap = self.snapshots.iter().filter(|s| s.tick <= tick).max_by_key(|s| s.tick).cloned();
        if let Some(s) = snap {
            self.tick = s.tick;
            self.units = s.units;
            self.carries = s.carries;
            self.rng = Rng::from_state(s.rng);
            self.series.truncate(s.series_len);
            self.totals = s.totals;
            self.events.retain(|e| e.tick <= s.tick);
            let t = s.tick;
            self.event(EventKind::Rule, None, None, format!("rewind {}", t), None);
            t
        } else {
            self.tick
        }
    }

    pub fn branch(&self, salt: u64) -> Sim {
        let mut rng = Rng::new(self.seed ^ self.tick.rotate_left(17) ^ salt);
        for _ in 0..8 {
            rng.next_u64();
        }
        Sim {
            seed: self.seed,
            tick: self.tick,
            graph: self.graph.clone(),
            units: self.units.clone(),
            lexicons: self.lexicons.clone(),
            carries: self.carries.clone(),
            rng,
            series: self.series.clone(),
            events: self.events.clone(),
            snapshots: Vec::new(),
            game: self.game.clone(),
            params: self.params.clone(),
            totals: self.totals,
            concept: self.concept.clone(),
            aspect_bins: self.aspect_bins.clone(),
            baseline: self.baseline.clone(),
            last_mutation: self.last_mutation.clone(),
        }
    }

    pub fn snapshot_capsule(&self) -> Capsule {
        let m = self.last();
        let val = serde_json::json!({
            "tick": self.tick,
            "agents": self.graph.agents.len(),
            "channels": self.graph.channels.len(),
            "units": self.units.len(),
            "seed": self.seed,
            "concept": self.concept,
            "metrics": {"r_m": m.r_m, "mu_m": m.mu_m, "c_phi": m.c_phi, "delta_s": m.delta_s, "h_c": m.h_c}
        });
        Capsule::seal(
            vec![],
            self.tick,
            &format!("sim-{:06}", self.tick),
            "memeforge",
            Producer::MemeForge,
            Payload::GraphSnapshot(val),
            vec![TraceEntry { stage: "sim".into(), rule: "snapshot".into(), detail: format!("tick {}", self.tick) }],
        )
    }

    pub fn status_line(&self) -> String {
        let m = self.last();
        format!(
            "tick {} · agents {} · units {} · R {} · μ {:.2} · Cφ {:.2}",
            self.tick,
            self.graph.agents.len(),
            self.units.len(),
            m.r_m,
            m.mu_m,
            m.c_phi
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus::{Corpus, Item};
    use crate::derive::derive;
    use crate::langs::Langs;
    use std::path::Path;

    fn derived(corpus: &mut Corpus, langs: &Langs) -> Derived {
        corpus.reindex(2, langs);
        derive(corpus, langs, 20)
    }

    fn sample() -> (Corpus, Langs) {
        let langs = Langs::load(Path::new("assets"));
        let mut c = Corpus::default();
        let now = 1_700_000_000;
        for (i, t) in [
            "Завод выпустил партию насосов 12.03.2026 для теплосети.",
            "Партия насосов отгружена на склад теплосети 13.03.2026.",
            "Сборная выиграла матч 3:1, тренер похвалил защиту.",
            "Матч сборной закончился победой 3:1.",
        ]
        .iter()
        .enumerate()
        {
            c.add_item(Item::new(&format!("s{}", i), "", "t", t, Some(now + i as i64), now));
        }
        (c, langs)
    }

    #[test]
    fn same_seed_same_run_and_caps() {
        let (mut c, langs) = sample();
        let d = derived(&mut c, &langs);
        let spec = GraphSpec { clusters: 2, per_cluster: 6, bridges: 1 };
        let mut a = Sim::new(7, &spec, d, GameParams::default());
        let d2 = derive(&c, &langs, 20);
        let mut b = Sim::new(7, &spec, d2, GameParams::default());
        for _ in 0..60 {
            assert_eq!(a.step(), b.step());
        }
        assert_eq!(a.last().r_m.to_bits(), b.last().r_m.to_bits());
        assert!(a.units.len() <= MAX_MEMES);
        assert!(a.carries.iter().all(|x| x.len() <= MAX_CARRY));
    }

    #[test]
    fn rewinds_and_branches() {
        let (mut c, langs) = sample();
        let d = derived(&mut c, &langs);
        let mut s = Sim::new(3, &GraphSpec { clusters: 2, per_cluster: 5, bridges: 1 }, d, GameParams::default());
        for _ in 0..40 {
            s.step();
        }
        let mark = s.tick;
        let units = s.units.len();
        for _ in 0..20 {
            s.step();
        }
        assert_eq!(s.rewind(mark), mark);
        assert_eq!(s.units.len(), units);
        let b = s.branch(5);
        assert_eq!(b.tick, s.tick);
    }
}
