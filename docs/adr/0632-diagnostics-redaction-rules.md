# 0632 — Diagnostics redaction: secrets, e-mail, project and home paths, user and host names; keep what debugging needs

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for F-05a, under spec §13.0 · **Tickets:** F-05a · **Related:** ADRs 0631, 0572 (debugger secret masking)

## Context
Iridis logs paths, command lines, environment lines (the toolchain doctor prints `PATH`)
and settings. A tester attaching an archive to an issue may be sharing it with strangers.
The ticket asks for secrets, home-directory user names and project paths to be removed
"where sensible", in a module with unit tests.

## Research
- **Sentry's data scrubbers** (server and SDK defaults) remove values whose *key* matches
  a list: `password`, `secret`, `passwd`, `api_key`, `apikey`, `auth`, `credentials`,
  `mysql_pwd`, `privatekey`, `private_key`, `token`, `session`, `cookie` and similar. They
  also remove credit-card-like numbers, and IP addresses as an option. Key-based matching
  is the baseline everyone uses.
- **Secret scanners** (GitHub secret scanning, gitleaks, trufflehog) match *value
  formats* with fixed prefixes: `ghp_` / `gho_` / `ghu_` / `ghs_` / `ghr_` / `github_pat_`,
  GitLab `glpat-`, AWS `AKIA` / `ASIA` access key ids, Slack `xox[abprs]-`, Stripe
  `sk_live_` / `rk_live_`, Google `AIza`, npm `npm_`, PEM `-----BEGIN … PRIVATE KEY-----`
  blocks, JWTs (`eyJ…`). Prefix formats have almost no false positives.
- **Apple unified logging** redacts dynamic strings as `<private>` unless marked public.
  Placeholders that say *what* was removed keep a log readable.
- **VS Code's issue reporter** and JetBrains' log collection redact little or nothing; they
  rely on the user reviewing. The preview (ADR 0631) does that for us. Redaction removes
  the common leaks, so the review is a check rather than a hunt.
- **What Iridis actually writes:**
  - absolute paths of the project, home, toolchains and `_build`;
  - `PATH` in the doctor report;
  - `mix` argv;
  - loopback ports of owned processes;
  - the node name (`iridis_42@host`);
  - settings keys, and user keymap lines.
  - Elixir projects keep secrets in `config/*.exs` (`secret_key_base`,
    `signing_salt`, database passwords), `HEX_API_KEY`, and the distribution cookie
    (`-setcookie`).

## Decision
One `Redactor` per export, built from a `Scope` (home, user name, host name, open
projects). It runs these rules in order, and each kind is counted for the preview:

1. **Secrets → `<redacted>`:**
   - PEM private keys;
   - the token formats above;
   - `Authorization:` values (the scheme is kept);
   - URL credentials;
   - secret query parameters;
   - `-setcookie` / `--cookie` values;
   - any `key = value`, `key: value`, `"key": "value"` or `key => value` whose key has
     a secret word (`password`, `passwd`, `passphrase`, `pwd`, `secret`, `token`,
     `api_key`, `apikey`, `private_key`, `access_key`, `credential(s)`, `cookie`,
     `salt`, `auth`, `bearer`) as a whole `_`/`-`/`.`-separated part. So
     `secret_key_base`, `signing_salt` and `HEX_API_KEY` match, and `max_tokens` and
     `author` don't.
2. **E-mail addresses → `<email>`.**
3. **Paths:**
   - each open project root (and its canonical form) → `<project>`, longest first;
   - home → `~`;
   - any other `/home/x`, `/Users/x` or `X:\Users\x` → `…/<user>`, except `Public`,
     `Shared`, `All Users` and similar.

   Paths match with either slash, case-insensitively on macOS and Windows. They need at
   least two components, so `/` or `C:\` alone never matches.
4. **Names:**
   - the host name (and its short form) → `<host>`, before the user name, so
     `jdoe-laptop` becomes `<host>`;
   - the user name as a whole word → `<user>`.

   A name is replaced on its own only when it has at least three characters and is not
   generic: `root`, `admin`, `user`, `dev`, `runner`, `ubuntu`, `docker`, `local`,
   `mix`, `elixir`, and path words such as `home`, `tmp`, `src`, `app`, `data`. If no
   user variable is set, the name is taken from the home directory only when its parent
   is `home` or `Users`. That fixes a case found in the container screenshots: with
   `HOME=/tmp/home` the name "home" would have turned `/home/x` into `/<user>/<user>`.

**Kept:**
- IP addresses and ports: Iridis logs loopback addresses, which are useful;
- module, function and project-relative file names;
- versions, timings and GPU and OS details.

Package names in `mix.lock` are not in the archive.

**Measured:** building the patterns takes about 3 ms. Redacting 4 MiB of log text with a
secret, an e-mail, a path and a host name on every fourth line takes 35–45 ms (release,
load 21 on 16 threads). The UI thread does neither.

**Tests** (`crates/ide-diag/src/redact.rs`, fictional user `jdoe`) cover:
- each token format;
- secret keys, including `secret_key_base`, and their false friends;
- PEM blocks and e-mails;
- the project, home and other homes;
- Windows paths with either slash;
- names as words, the generic and short names, and the home-owner rule;
- the counts;
- a canary test: a file seeded with one value of every kind, none of which may survive.

`bundle.rs` checks the same through `collect` and the zip.

## Alternatives
| Option | For | Against | Verdict |
|---|---|---|---|
| A. Key words + value formats + scope (paths, names) (chosen) | Covers what Iridis logs; few false positives; testable | Unknown secret formats without a key slip through, and the preview is the backstop | **Chosen** |
| B. Entropy-based secret detection | Catches unknown tokens | Flags hashes, beam checksums, SHA-256 pins and trace ids everywhere, which ruins the logs | Rejected |
| C. Hash names and paths (stable pseudonyms) | Lets us correlate two paths | Reversible by guessing a short user name; placeholders read better | Rejected |
| D. Drop whole lines with anything suspicious | Simple | Loses the context a bug report needs | Rejected |
| E. Redact IP addresses | Sentry offers it | Iridis only logs loopback and LAN node addresses, which are useful for distribution bugs | Rejected for the alpha |

## Consequences
- A new log line with a new kind of secret needs either a secret key word or a rule here,
  plus a canary in the test.
- Placeholders are stable strings (`<redacted>`, `<email>`, `<project>`, `<user>`,
  `<host>`, `~`) that the README in each archive explains.
