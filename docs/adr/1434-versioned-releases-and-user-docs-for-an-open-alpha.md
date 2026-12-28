# 1434 — Versioned releases, permanent download links and user docs for an open alpha

**Status:** accepted
**Date:** 2026-12-28 · **Decided by:** lead · **Tickets:** F-05a · **Related:** ADRs 1210, 1212, 1432, 1433

## Context
Iridis is about to be shown to developers outside the project, several of them sceptical of
software written with LLMs. What they meet first was built for internal testing:

- The release was a moving pre-release tag `demo-latest` titled "Iridis demo (<commit>)",
  with packages named `Iridis-demo-…` and version `0.0.1`.
- The README told Linux users to download with `gh release download`, which needs the
  GitHub CLI installed and signed in.
- The README inside the Windows and macOS packages was the manual test log: 2,495 and
  2,044 lines, most of them checklists named after tickets and hardening batches. It was
  also the only feature tour.
- Started from an unzipped Windows or macOS package, Iridis always opened the bundled
  `sample_project`, even after the user had opened their own project.
- On a first Linux install `~/.local/bin` is often not on `PATH` yet, and `install.sh`
  still printed `iridis …` as the command to run.

## Decision
1. **Version and names.** The workspace version is `0.1.0-alpha.1`. Packages are
   `Iridis-linux-x86_64.tar.gz`, `Iridis-windows-x86_64.zip` and
   `Iridis-macos-<arch>.zip`, with no version in the file name.
2. **Releases.** Each release gets its own tag (`v0.1.0-alpha.1`, then `-alpha.2`, …) and
   is published as GitHub's *latest* release, not as a pre-release. The version says it is
   an alpha. Being *latest* makes
   `https://github.com/jwsinner/iridis/releases/latest/download/<file>` a permanent link,
   which the README uses. `demo-latest` is retired.
3. **Docs.**
   - The repository README is for a visitor deciding whether to try Iridis: a screenshot,
     a three-step install per platform with direct links, what to expect on first run,
     features, privacy, known issues, how to report a problem.
   - `docs/user-guide.md` is the feature tour, written for users, with no ticket ids.
   - Each package's README is short and the same shape on all three platforms: start it,
     the first few minutes, where things are, if something goes wrong, reporting, removal,
     licences. It links to the user guide.
   - The manual test checklists move unchanged to `docs/testing/manual-checks-windows.md`
     and `docs/testing/manual-checks-macos.md`.
   - The release notes state what has been tested on each platform, instead of listing
     macOS (Intel and Apple silicon) and arm64 Linux as running.
4. **Startup folder.** With no folder or file on the command line, Iridis opens the last
   session's folder if it still exists, and the `sample_project` next to the executable
   only when there is none.
5. **install.sh** prints `~/.local/bin/iridis` as the full path when `~/.local/bin` isn't
   on `PATH`, and leads with the command that opens the sample project.

## Alternatives considered
- **Keep `demo-latest` and only rename the files.** A tag named "demo" and a pre-release
  badge tell a visitor the project isn't meant to be used. Pre-releases also can't be
  reached through `releases/latest/download/`, so links would name a tag forever.
- **Put the version in each file name** (`Iridis-0.1.0-alpha.1-linux-x86_64.tar.gz`). Every
  release would change the README's links and the install commands people copy. The
  version is in the package's `VERSION` file and the About dialog.
- **Mark releases as pre-releases and link to the releases page.** That adds a step for
  every user and is the step people get wrong (picking the source archive).
- **A `curl … | sh` installer.** It is one line shorter. But it runs a remote script
  unseen, which the sceptical readers this is for distrust. With three lines, they can
  read `install.sh` before running it.
- **Delete the test checklists.** The founder's Windows and macOS checks are still to do.
  They move out of the user's way, not out of the repository.
- **Keep the sample-first startup for packages.** It helped a demo that was opened once.
  For daily use, it sends people back to the sample every time they start the app.

## Consequences
- Old `demo-latest` links stop working once that release is removed. They were shared
  only with early testers.
- A release now means: bump the version, build, create the tag and release, mark it
  latest. Release notes are written per release.
- Changing the workspace version invalidates the caches keyed on it (dependency index,
  git status cache) once.
