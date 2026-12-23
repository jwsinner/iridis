# 1023 — The settings file documents every setting, its default and its palette command (DBG-09's Settings row)

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch E, under spec §13.0 · **Tickets:** DBG-09, hardening E · **Related:** ADRs 0452 (the settings file), 0917 (Toggle Debugger on Launch)

## Context
DBG-09 asked for a Settings row for *Toggle Debugger on Launch*. Iridis has no Settings
page. `settings.txt` is the settings surface (ADR 0452), and its template explained only
the five appearance keys. `debug.enable_on_launch` and fourteen other keys could be found
only in the palette or the code.

Conventions:
- **VS Code:** *Open Default Settings (JSON)* lists every setting with its default and a
  comment.
- **Zed:** `default.json` is the documented list. Users copy lines into their own file.
- **IntelliJ, Xcode:** a GUI settings page.

## Alternatives

| Option | Developer experience | Risk |
|---|---|---|
| **A. A commented key list at the end of `settings.txt`: every user key, its values with the default first, and the palette command in brackets; added once to an existing file** | one place answers "what can I set?", Zed-style; DBG-09's row is `debug.enable_on_launch on\|off [Toggle Debugger on Launch]` | the list must follow new keys: a test checks every key in `settings::USER_KEYS` is listed, and every bracketed command exists |
| B. A Settings page | IntelliJ-like | a new feature in the hardening window (ADR 0711) |
| C. Leave the file as it is | none | DBG-09 stays open |

## Decision
A.
- `open_user_file` appends the list once to a file that lacks its first line. The lines
  are comments, which the settings reader already keeps as they are.
- The save notice says what applies when: "appearance applies now, other settings when
  Iridis next starts".

## How to overrule
Remove `SETTINGS_HELP` from `workspace_chrome.rs`, or build a Settings page after the alpha.
