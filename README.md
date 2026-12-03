# MemeForge Studio

Настольный движок для моделирования и аудита информационной среды: **MEMEFORGE** (распространение,
мутации, метрики, теория игр) и **INVARIANT-CORE** (аудит утверждений, независимость источников,
противоречия, аномалии, состязательная фальсификация).

Rust + egui. Один код на Windows, Linux и macOS. Без браузера, без Python, без платформенных SDK.
Язык, темы, аспекты и словари — данные, а не константы.

![Симуляция](docs/screenshots/sim.png)

## Возможности

- **Сбор**: произвольные RSS/Atom-ленты, отдельные URL (HTML→текст), файлы, каталоги, NDJSON;
  дедупликация по SHA-256; список источников редактируется, никакое издание не зашито.
- **Анализ**: локальные эвристики всегда; ИИ — опционально, через любой OpenAI-совместимый эндпоинт
  (OpenAI, OpenRouter, Ollama, LM Studio, vLLM).
- **Мультиязычность**: языковые паки `assets/langs/*.json` (ru, en, zh, ar) + определение письменности
  по Unicode, статистические стоп-слова корпуса, сегментация без пробелов для Han/Kana/Thai.
- **MEMEFORGE**: граф агентов/каналов, 6 ролей, 5 операторов мутаций, метрики `R_m, μ_m, C_φ, Δ_s, H_c`,
  платёжная матрица 4×4 и репликаторная динамика, снапшоты, откат, ветвление.
- **INVARIANT-CORE**: капсулы с SHA-256, группировка утверждений по скелету, независимость источников
  (каскад схлопывается), противоречия по числам/датам/цитатам, дрейф, детектор аномалий,
  калиброванный отчёт с интервалом и списком недостающих данных.
- **Трассы и выгрузка**: журнал событий по тикам, откат к снапшоту из интерфейса, экспорт капсулы
  и калиброванного отчёта (Markdown + JSON), CLI `--report out.md` / `--digest <url>`.
- **Детерминизм**: одинаковый seed и корпус → одинаковый прогон бит-в-бит (проверяется в selftest).

## Скриншоты

| Сбор | Корпус |
|---|---|
| ![](docs/screenshots/collect.png) | ![](docs/screenshots/corpus.png) |

| Аудит | Настройки ИИ |
|---|---|
| ![](docs/screenshots/audit.png) | ![](docs/screenshots/settings.png) |

## Сборка и запуск

Нужен Rust 1.80+ (проверено на 1.97).

```bash
cargo run --release            # окно
cargo run --release -- --demo  # окно с демонстрационным набором
cargo run --release -- --selftest   # headless-прогон движка с числами
cargo test                     # тесты движка
```

Windows: `run.bat` (собирает и запускает). Linux/macOS: `./run.sh`.

Артефакт: `target/release/memeforge-studio` (`memeforge-studio.exe` на Windows) — один файл,
рядом нужен каталог `assets/` (языковые паки). Без `assets/` работают встроенные паки.

## ИИ

Вкладка **Настройки**:

```
Base URL: https://api.openai.com/v1   (или http://localhost:11434/v1 для Ollama)
Model:    gpt-4o-mini                 (или llama3.1, qwen2.5 и т.п.)
API key:  sk-...                      (для локальных можно пустой)
JSON mode: вкл                         (провайдеры без response_format — выключить)
```

Ключ хранится локально в `memeforge-config.json` рядом с приложением и никогда не попадает в отчёты.
Без ключа работает локальный анализатор: предложения → утверждения, факты по правилам, сущности —
коллокации, темы — TF-IDF/k-means.

## Языковые паки

`assets/langs/<code>.json` — стоп-слова, месяцы, концы предложений, кавычки, маркеры эмоций,
подсказки типов сущностей, маркеры дат. `assets/ui/<code>.json` — строки интерфейса.
Новый язык = новый JSON-файл, пересборка не нужна.

## Архитектура

```
src/
  corpus.rs    элементы, утверждения, сущности, темы, факты (без сети и GUI)
  ingest.rs    HTTP, RSS/Atom, HTML→текст, файлы
  analyze.rs   ИИ + эвристика
  langs.rs     языковые паки (данные)
  derive.rs    корпус → юниты и лексика мутаций
  meme.rs      MemeUnit и 5 операторов
  sim.rs       граф, шаги, метрики, снапшоты, откат, ветвление
  invariant.rs аудит, атаки, статусы, интервалы
  capsule.rs   конверт капсулы, канонизация, SHA-256
  game.rs      матрица выплат и репликатор
  ui.rs        egui-интерфейс
```

Подробности и таблицы конфликтов — в [docs/DECISION.md](docs/DECISION.md).

## English (short)

MemeForge Studio is a native cross-platform (Windows/Linux/macOS) desktop engine in Rust + egui with two
workflows: **MEMEFORGE** — agent/channel graph, mutation operators, meme metrics and game-theoretic
equilibrium; **INVARIANT-CORE** — corpus audit with source-independence collapse, factual contradictions,
semantic drift, anomaly detection and calibrated reports. Data collection is RSS/Atom + URLs + files;
analysis is local heuristics by default, optional via any OpenAI-compatible endpoint. All language and
domain knowledge lives in editable JSON packs — no hardcoded vocabularies in the code.

```bash
cargo run --release -- --demo     # GUI with a synthetic demo corpus
cargo run --release -- --selftest # headless pipeline with printed numbers
```

## Ограничения

- Проверено на Windows x86_64; Linux/macOS собираются из того же кода, но бинарники здесь не собраны.
- Сайты без серверного HTML (JS-only) не читаются — сбор сообщает причину.
- Генеративный контур моделирует структуру распространения, а не производит контент под реальную
  аудиторию; коннекторов к соцсетям нет (см. «Рамка применения» в решении).
