# 0970 — AI coding agents: open protocols only; Iridis serves its knowledge over MCP and hosts agents over ACP; no vendor-specific integrations

**Status:** accepted (post-alpha; the founder can overrule)
**Date:** 2026-12-23 · **Decided by:** lead, under spec §13.0 · **Tickets:** AI-01, AI-02 · **Related:** ADR 0710 (plugins), G9 (untrusted folders run nothing), spec §117 (out of scope)

## Context
The founder asked what support for Claude (Claude Code) and Codex would look like. Anthropic and OpenAI maintain their own VS Code and JetBrains extensions, but a small team can't keep a separate integration per vendor in step with their releases.

Where things stand (December 2026):
- **Agent Client Protocol (ACP).** An open protocol between editors and coding agents, JSON-RPC over stdio. Zed is the reference client. JetBrains, Neovim plugins and Emacs also implement it. There is a public registry of agents.
  - Claude Code joins through the `claude-agent-acp` adapter.
  - Codex joins through `codex-acp`, published by the ACP organisation.
  - Gemini CLI and others support ACP directly.
  - The Rust SDK, the `agent-client-protocol` crate, is Apache-2.0.
- **Claude Code's own IDE protocol.** The IDE runs a localhost WebSocket MCP server and writes a lock file under `~/.claude/ide/`. Anthropic doesn't document it; community clients (claudecode.nvim, an Emacs package, an Obsidian plugin) reverse-engineered it, and it can change between Claude Code versions. It only serves Claude Code.
- **Codex App Server.** OpenAI's JSON-RPC interface for deep integrations, which its VS Code extension uses. OpenAI says it did not start out as a stable API. It only serves Codex.
- **Model Context Protocol (MCP).** Every major agent (Claude Code, Codex, Gemini CLI and others) can call tools from an MCP server the user configures.
- **What works today.** Both CLIs run in Iridis's integrated terminal (C-06) like any terminal program, editing files on disk. Iridis's watcher picks up the changes, so this works without integration code.

## Decision
1. **Alpha: no integration code.** Running `claude` or `codex` in the integrated terminal is the supported path. The release notes say so, and a check that both TUIs render and take input correctly goes into the hardening list.
2. **AI-01: Iridis as an MCP server (first).** Iridis offers what it knows to any agent as MCP tools. The MCP server is local only, needs a token, and is off until the user enables it. Its tools cover:
   - the index: definitions, references, symbols and docs;
   - Problems, Go to Suspect's suspects and fixes (O-02), and test results;
   - in trusted projects only, through the helper: the supervision tree, process state and messages.

   These are Iridis's own tools over a stable open protocol, so the maintenance is ours by design. It is also where Iridis differs from other editors: an agent can ask the running BEAM, not just read files.
3. **AI-02: Iridis as an ACP client (second).** An agent panel speaks ACP. Claude, Codex and Gemini come from the ACP registry, downloaded or run at runtime with consent and never bundled.
   - Edits arrive as Iridis diffs (C-19's preview) with native accept and reject.
   - Permission prompts are native.
   - The agent's terminal commands go through `ide-term`/`ide-proc` under the trust rules.
   - Users sign in through the vendor's own flow. Iridis stores no API keys and takes no part in billing.
   - We implement ACP from the spec and the Apache-2.0 Rust crate. Zed's client is GPL, so it isn't used, read for code or ported.
4. **Rejected:**
   - **Per-vendor integrations** (Claude Code's lock-file protocol, the Codex App Server): an undocumented or vendor-specific surface per vendor, which is the maintenance burden this ADR exists to avoid. We revisit only if a vendor documents and commits to a protocol that ACP can't carry.
   - **Our own agent or model API clients:** that means maintaining an agent, prompts, keys and billing. It's out of scope.
   - **Doing nothing:** testers will run agents anyway, and the MCP server lets the agents they already use see the BEAM.

## Constraints
- **Off by default.** Nothing leaves the machine until the user turns on an agent or the MCP server for a project. The settings show which vendor receives code. There is no telemetry.
- **Untrusted folders:** the agent panel and the MCP server's runtime tools are disabled, because agents run commands (G9). Index-only MCP tools need a per-project opt-in.
- **Performance:**
  - Agents run in their own processes.
  - Panel streaming is batched per frame and virtualised.
  - Nothing is loaded and nothing runs while the features are off.
  - No change to the typing path. `edit.input` must hold with an agent streaming edits.
- **Dependencies:** `claude-agent-acp` needs Node.js. AI-02 detects it and offers guidance rather than bundling it. Check each adapter's licence at ticket start (we run them, we don't ship them).

## Consequences
- What we maintain: one MCP server of our own tools, and one ACP client. Vendors and the ACP community maintain the agents and adapters.
- **Risk:** adapters can lag the vendors' own extensions on new features. We accept that, and it is the vendors' and the adapters' work, not ours.
- **Risk:** ACP changes versions. Pin a protocol version, test against the registry's Claude and Codex agents in a gated suite, and follow the spec's capability negotiation.
