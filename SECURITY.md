# Security Policy

## Supported Versions

Neuron is under active `0.2.x` development. Security fixes are applied to `main` and released in the next version.

| Version | Supported |
| --- | --- |
| Latest release (`0.2.x`) / `main` | Yes |
| Older releases | No |

## Reporting a Vulnerability

Please **do not** report security vulnerabilities through public GitHub issues or pull requests.

Instead, report them privately using [GitHub Security Advisories](https://github.com/Kwinzz/Neuron/security/advisories/new) on this repository. If private reporting is unavailable, open a minimal issue asking for a private contact without disclosing technical details.

Include when possible:
- A clear description of the vulnerability and its potential impact.
- Step-by-step reproduction instructions or a minimal proof of concept.
- The affected Neuron version, OS (Windows / Linux / Android), and relevant configuration (e.g., remote access level, cross-device tools, internet relay mode).

We aim to acknowledge reports within a few days and coordinate a fix before public disclosure.

## Security Model Summary

Neuron drives local CLI AI agents on your behalf and can optionally pair with your other devices over encrypted P2P connections (`iroh` QUIC):

- **Local agents:** Neuron does not sandbox third-party CLIs beyond their own flags and permission modes. Enabling `bypassPermissions` ("Allow everything") or `planAutoApprove` grants the agent broad execution privileges on the local machine.
- **Pairing:** Devices pair using a 6-digit code over SPAKE2 bound to both Ed25519 endpoint IDs with mutual BLAKE3 confirmation (3 attempts max, 2-minute window). Pairing over the internet is disabled unless explicitly enabled.
- **Remote access levels (deny-by-default):**
  - `read` — view dashboards, projects, chats, quotas, and memories.
  - `chat` — send/create chats inside existing projects, stop chats, answer approvals, and use `manual` / `plan` / `acceptEdits` modes.
  - `full` — arbitrary folders, `bypassPermissions` / `auto` / `dontAsk`, `planAutoApprove`, mutating slash commands (`/mcp`, `/plugin`, `/features`), `.neuron/context.md` edits, global memory edits, project/thread deletion, and cross-device host workspace access.
- **Cross-device workspaces:** File tools are off by default (`allow_remote_tools = false`), and remote shell execution requires a separate opt-in (`allow_remote_shell = false` by default). Remote writes to `.git/` are blocked and read-only `git` commands disable config-driven hooks/fsmonitor/external diff helpers.
- **Local control channel:** Uses a user-scoped Windows named pipe (remote clients rejected, current-user DACL) or a `0o600` Unix socket inside a `0o700` data directory with `peer_cred` UID verification, plus an admin token (`control.token`) and scoped per-session MCP tokens.
