# Alpha issue template

Copy this into a new issue and fill it in. The lead will put the same fields into a GitHub
issue form (proposed as exact text in ADR 0635); until then, this page is the template.

Before you start, please check [known-limitations.md](known-limitations.md). The problem
may already be listed there.

---

**Title:** one line, for example "Rename module leaves the old alias in a HEEx template"

### What happened

What you did, step by step, and what you saw. Include the exact error text if there was
one.

1.
2.
3.

### What you expected

### How often

- [ ] Every time
- [ ] Sometimes
- [ ] Once

### Where

- **Area:** editor / language features / debugger / refactoring / macro viewer / live
  reload and IEx / tests / runtime view / generators / New Project / Hex packages /
  toolchain / performance / crash / other
- **OS:** macOS / Windows / Linux (the diagnostics archive has the version)
- **Project:** Phoenix / plain Mix / umbrella / Nerves / other. Is it public? A link, or a
  small project that shows the problem, helps most.

### Diagnostics

Attach the zip from **Help → Export Diagnostics…** (on Windows and Linux, the **?**
button in the toolbar, or "Export Diagnostics" in the command palette).

- [ ] I looked at the files in the preview before saving the archive.
- [ ] I attached the archive, or I explain below why I can't.

The archive holds the Iridis version and commit, your OS and GPU, the toolchain report,
the recent performance trace, the logs and your settings. Secrets, e-mail addresses, your
user and computer names, and your project and home paths are replaced before you see the
preview. Iridis never uploads it.

### Anything else

Screenshots, a screen recording, or what you tried that didn't help.
