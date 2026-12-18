# Adding an AI Agent to Neuron

Neuron supports two ways to run an additional CLI agent:

1. **Generic CLI profile (no code)** — best for simple one-shot or interactive terminal CLIs.
2. **Built-in `AgentAdapter` (Rust + TypeScript)** — required for streaming structured tool calls, session resume, interactive permissions, MCP injection, or quota reporting.

---

## Option 1: Generic CLI Profile (No Code)

Open **Settings → Agents & CLIs → Generic CLIs** and create a profile (`GenericCliProfile` in `src-tauri/src/app_settings.rs`):

- `command`: executable name or path.
- `args`: argument list. Include `{prompt}` if the CLI takes the prompt as an argument; otherwise Neuron writes the prompt to `stdin`.
- `pty`: enable for CLIs that require a pseudo-terminal (Neuron handles `ESC[6n` cursor-position queries under Windows ConPTY and strips ANSI escapes via `vte`).

Each message spawns one stateless process. There is no session resume, structured tool call rendering, permission prompt forwarding, or automatic MCP injection.

---

## Option 2: Built-in `AgentAdapter`

### Core Rust contract

Defined in `src-tauri/src/agents/mod.rs`:

- `AgentAdapter` trait:
  - `kind(&self) -> AgentKind`
  - `supports_system_prompt(&self) -> bool` (if `false`, project context & memory are prepended to the first user message)
  - `start(&self, spec: &SessionSpec) -> AppResult<SessionHandle>`
- `SessionSpec`: working directory, prompt/model/effort, permission mode, MCP server configs, resume session ID, remote workspace metadata.
- `SessionHandle`: command channel (`SessionCommand`: `Prompt`, `Permission`, `Interrupt`, `SetMode`, `SetConfig`, `Shutdown`) and output event stream (`AdapterEvent`).
- `AgentKind` (`src-tauri/src/agents/events.rs`): enum serialized to TypeScript via `ts-rs`.

**Existing references to copy from:**
- Long-lived NDJSON stdio process: `src-tauri/src/agents/claude/`
- ACP JSON-RPC 2.0 protocol (good template for ACP-compatible CLIs): `src-tauri/src/agents/antigravity/`
- One-process-per-turn masked behind a session loop: `src-tauri/src/agents/codex/`
- Shared process/NDJSON plumbing: `src-tauri/src/agents/process.rs`

Keep stream parsing as pure functions tested against sanitized JSONL fixtures.

### Minimal Rust touchpoints

1. `src-tauri/src/agents/events.rs` — add variant to `AgentKind`, `ALL`, `as_str()`, and `parse()`.
2. `src-tauri/src/agents/<name>/mod.rs` + `src-tauri/src/agents/mod.rs` — implement `AgentAdapter`.
3. `src-tauri/src/agents/registry.rs` — register the adapter in `AgentRegistry::new` and check agent-specific branches (live `SetMode`, cost estimation, context window).
4. `src-tauri/src/agents/access.rs` — install/login commands, binary env override, and status probe.
5. `src-tauri/src/agents/catalog.rs` — model list discovery (if supported).
6. `src-tauri/src/agents/cli_updates.rs` — version check (if supported).
7. `src-tauri/src/db/providers.rs` — quota tracking support (plus an optional SQL migration in `src-tauri/migrations/` for a default quota card).

Optional capabilities live in `agents/extensions/`, `agents/local_commands.rs`, `agents/slash.rs`, `agents/oneshot.rs`, `memory/mcp.rs`, `memory/import.rs`, and `usage_import.rs`.

### Frontend touchpoints

1. Regenerate TypeScript bindings:
   ```bash
   cd src-tauri && cargo test --lib
   ```
2. Update exhaustive `Record<AgentKind, ...>` maps (the TypeScript compiler will point to every one):
   - `src/lib/agents.ts` (`AGENT_ORDER` and `AGENTS`)
   - `src/components/ui/AgentLogo.tsx`
   - `src/views/chat/agentGraphMeta.ts`
   - `src/components/extensions/ExtensionsBrowser.tsx`
   - `src/views/home/useUsageChartData.ts`
3. Add theme color tokens in `src/styles/index.css` (`--color-agent-<name>` and the next `--chart-N` token, because charts index by `AGENT_ORDER.indexOf(agent) + 1`).
4. Check feature helpers: `src/lib/crossDevice.ts`, `src/lib/modelEffort.ts`, `src/components/ui/CostLabel.tsx`, and `src/components/extensions/store/`.
5. `mobile/` shares these files through `src/` and has no separate `AgentKind` switch.

---

## Bonus: Recognizing a Sub-Agent CLI

If you only want Neuron's **Live threads** dock to detect another CLI spawned as a sub-agent (e.g., inside a shell command), you do **not** need a full adapter. Add it to:

- `PROGRAMS` / `PACKAGES` in `src-tauri/src/agents/subagents.rs` (with unit tests)
- `CLIS` in `src/components/shell/dock/subagentMeta.ts`
