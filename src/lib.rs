//! Движок MemeForge Studio: сбор, анализ, симуляция, аудит.
//! Библиотека отделена от GUI, чтобы движок тестировался и вызывался без окна.

pub mod analyze;
pub mod capsule;
pub mod corpus;
pub mod demo;
pub mod derive;
pub mod game;
pub mod ingest;
pub mod invariant;
pub mod langs;
pub mod meme;
pub mod metrics;
pub mod rng;
pub mod sim;
pub mod studio;
pub mod theme;

pub mod ui;
