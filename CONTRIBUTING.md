# Contributing to Neuron

Thanks for your interest in contributing! Neuron is a Tauri v2 desktop app (Rust + React/TypeScript) with a shared Android companion crate (`mobile/`).

## Prerequisites

- **Rust** 1.85+ (edition 2024) with `rustfmt` and `clippy`
- **Node.js** 20.19+ and npm
- **Tauri v2 prerequisites** — see the [Tauri guide](https://v2.tauri.app/start/prerequisites/) (C++ Build Tools & WebView2 on Windows; `webkit2gtk-4.1`, `gtk3`, `libayatana-appindicator`, `libxdo`, `librsvg2`, `openssl` on Linux)
- *(Optional)* Android SDK + NDK + `rustup target add aarch64-linux-android` if touching `mobile/plugins/`

## Local setup

```bash
git clone https://github.com/Kwinzz/Neuron
cd Neuron
npm ci
```

Run in development mode:

```bash
npm run dev:isolated     # recommended if you already use Neuron daily (uses ~/.neuron-dev)
npm run tauri dev        # uses your default data directory
npm run mobile:dev       # runs the phone companion UI in a desktop window
```

> **Tip:** Set `NEURON_DATA_DIR=<dir>` and `NEURON_NO_CLI_LOGS=1` to run with an isolated SQLite database without importing your local Claude Code / Codex logs.

> **Windows:** Never run a locally built `src-tauri\target\release\neuron.exe` with the default bundle identifier — it updates `HKCU\…\Run\Neuron` and Windows notification registration to point to the build folder.

## Repository layout

- `src-tauri/` — Rust backend (SQLite via `rusqlite`, agent adapters under `src/agents/`, MCP servers under `src/memory/` and `src/remote/`, P2P remote control via `iroh`, CLI & headless `neuron serve`). Default feature `desktop` gates desktop-only code.
- `src/` — React 19 + TypeScript strict + Tailwind CSS v4 + shadcn/ui frontend, Zustand stores (`src/stores/`), i18n (`src/i18n/{fr,en}/`).
- `src/bindings/` — **Generated** TypeScript bindings exported by `ts-rs` when running `cargo test`. Never edit by hand.
- `mobile/` — Android companion app reusing `src/` chat views and `neuron_lib` (`--no-default-features`).
- `packaging/` & `install.sh` — Linux packaging (`neuron-desktop` `.deb`, `.rpm`, Arch `PKGBUILD`) and installer script.
- `docs/` — Screenshots and architecture guides (including [adding-an-agent.md](docs/adding-an-agent.md)).

## Key conventions

- **Rust:**
  - No `unwrap()` / `expect()` outside tests.
  - All SQLite access goes through `Db::call` (never block the async Tokio runtime).
  - Use `tracing` for logs (no `println!`).
  - IPC types derive `Serialize` (+ `Deserialize` if incoming) and `ts_rs::TS` with `#[ts(export)]` and `#[serde(rename_all = "camelCase")]`; tag `i64`/`u64` fields with `#[ts(type = "number")]`.
  - Schema changes use append-only SQL migrations in `src-tauri/migrations/NNNN_*.sql`.
  - Format with `cargo fmt` (`src-tauri/rustfmt.toml`).
- **TypeScript / UI:**
  - Strict TypeScript, no `any`. Import IPC types from `@/bindings/`.
  - All `invoke()` / `listen()` calls go through `src/lib/ipc.ts`.
  - No hardcoded user-facing text: add keys to **both** `src/i18n/fr/<ns>.ts` and `src/i18n/en/<ns>.ts` and read via `t("ns.key")` (never at module top level). Backend user-facing strings use `tr!("fr", "en")`.
  - UI vocabulary: use **chat** (not *thread*) for user-facing text (internal types/tables keep `thread`).
  - Zustand selectors must never return fresh objects or arrays without `useShallow` (causes infinite re-renders in React 19).
  - Use shadcn/Neuron CSS tokens (no raw hex values in components). Keep WebKitGTK compatibility in mind (no `requestIdleCallback` without `src/lib/idle.ts`, no `field-sizing`, no unguarded `backdrop-blur` on Linux).
- **Remote security:**
  - `src-tauri/src/remote/dispatch.rs` is deny-by-default. Any new command exposed remotely must specify its minimum `AccessLevel` (`Read`, `Chat`, or `Full`) and be covered by unit tests.
  - Keep `src-tauri/tauri.conf.json` and `src-tauri/tauri.linux.conf.json` window arrays in sync whenever editing `app.windows`.
- **Project log:**
  - Record notable changes in `project.md` (status section and a dated entry at the top of the changelog).

## Checks before opening a PR

```bash
npm run typecheck
npm test
npm run build
npm run mobile:build

cd src-tauri
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --lib --no-default-features
```

If you changed any `ts-rs` type, commit the updated files in `src/bindings/`.

If you edited shell scripts (`install.sh`, `packaging/linux/*.sh`), also check:

```bash
bash -n install.sh packaging/linux/*.sh packaging/linux-build-env.sh
```

## Pull request guidelines

- Keep PRs focused on one clear change; avoid unrelated refactors.
- Add or update unit tests for bug fixes, security checks, and new parsers.
- For UI changes, include a screenshot (especially for light/dark contrast or the *Liquid glass* theme).
- Fill out the PR template and note which checks you ran locally.

## Release note (for maintainers)

A version bump updates 7 files together (validated by `.github/workflows/windows-release.yml` on tag push):
`package.json`, `package-lock.json`, `src-tauri/Cargo.toml`, `mobile/src-tauri/Cargo.toml`, `src-tauri/Cargo.lock`, `src-tauri/tauri.conf.json`, and `packaging/arch/PKGBUILD`.
