# Roadmap

This roadmap reflects work already tracked in `project.md` and `README.md`. Items are priorities, not guaranteed release dates.

## Release & Supply-Chain Readiness

- Choose and commit an explicit open-source `LICENSE` file (and align `Cargo.toml`, `package.json`, `PKGBUILD`, and `build-rpm.sh` metadata).
- Add cryptographic signatures (e.g., Ed25519 / minisign) alongside `SHA256SUMS` for releases and verify them in `install.sh` and the in-app updater.
- Pin GitHub Actions dependencies to commit SHAs.
- Add a version-bump helper script for the 7 files touched on each release.

## Platform Validation

- Validate headless Linux CLI & systemd service (`neuron serve`, `neuron service`, `0600` socket, invitation pairing) on Arch and Debian/Ubuntu.
- Validate the `neuron` → `neuron-desktop` package rename upgrade path on Debian, Fedora, and Arch.
- Validate *Liquid glass* theme and non-blur rendering on Linux/WebKitGTK and Android.
- Validate cross-device execution and cross-device inter-chat end-to-end across two separate machines.

## Security Follow-Ups

- Move `NEURON_MCP_TOKEN` off child-process command lines (`argv`) for Claude Code and Codex (using restricted temp config files or env forwarding where supported by the CLI).
- Add explicit current-user Windows DACLs on `control.token` and `remote.key` (reusing the named-pipe security descriptor in `control.rs`).
- Add per-client QUIC connection caps and a concurrency cap on unauthenticated `PAIR_ALPN` handshakes in `remote/node.rs`.
- Reject Windows UNC paths (`\\host\share`) in agent-supplied paths (`open_folder`, `local_image_checked`) to prevent outbound SMB probes.

## Mobile Companion (Android)

- Background push notifications when the phone app is closed (e.g., ntfy / UnifiedPush).
- In-app language switcher in Android Settings (synced with Rust `i18n`).

## Extensibility

- Documented in [docs/adding-an-agent.md](docs/adding-an-agent.md): evaluate extracting agent capability flags from `registry.rs` into `AgentAdapter` when adding a fourth built-in CLI agent (e.g., reusing the ACP protocol pattern from `agents/antigravity/acp.rs`).
