# O-02 perf: what the actionable errors cost, and `edit.input`

Ticket O-02 (ADRs 0850, 0866). Budgets: none on the edit path. Finding the suspect is
lazy: it runs when an entry, notice or problem asks for it.

## The lazy work (measured in the app, debug build, under Xvfb)

| What | When | Where | Measured |
|---|---|---|---|
| Go to Suspect: one analysis (parse the output entry, read the files, compute fixes) | F4 or a Go to Suspect button | background executor | terminal 0.7, 5.1, 11.9 and 19.9 ms (4 runs; the tail is at most 600 lines); test failure 0.8 and 3.1 ms |
| The helper's CLAUSE_MATCH (FunctionClauseError without Elixir's marks) | when the card needs the comparison and an app runs | the app's VM, a separate process | about 2.4 ms per request; 3 s deadline, 4 M-word heap cap |
| Ctrl+. quick fixes: the line's diagnostics → fixes, plus Expert's code actions | Ctrl+. | background executor, Expert | list after 17.2 ms with Expert's 4 actions; Expert is waited for at most 350 ms |
| The failed-recompile banner | once per failed C-10 recompile | background executor, 300 ms after the failure | one analysis, as above |
| Problems: N-01's explanation of an Expert diagnostic | when the row is shown in the details pane | UI thread, cached by message | N-01's matcher on one message, once per selected message |

Nothing runs per keystroke, per diagnostic update or per output line.

## `edit.input`: main bbc8798 vs the branch

Method: release builds of both, run in `iridis-linux-run:spike` under Xvfb (llvmpipe),
`IRIDIS_PERF_EDIT=out.json IRIDIS_PERF_EDIT_LINES=10000`, fresh data dir and empty folder.
There were 8 rounds with the order swapped each round, on a shared machine (load 0.9–9.3).
Every run typed the same text (the same hash) with 0 lost frames.

| | work p95, median of 8 (ms) | painted p95 (ms) | handled p95 (ms) | work p95 in frames |
|---|---:|---:|---:|---:|
| main | 6.07 | 10.58 | 2.04 | 0.36 |
| branch | 6.12 | 10.75 | 2.07 | 0.37 |

- The paired differences in work p95 (branch − main) are −0.15, +0.08, +0.18, −0.09, +0.07,
  +0.13, −1.97 and +1.52 ms (median +0.08). The last two rounds landed in a faster mode
  on one side each.
- The difference is within the run-to-run spread, and the budget (1 frame) holds with
  room to spare. O-02 adds no code to the keystroke path.

Raw lines:

```
main 1 load 9.29 work_p95 6.26 painted_p95 10.75 handled_p95 2.13 work_frames_p95 0.38 lost 0 hash c707064a0747a050
branch 1 load 6.36 work_p95 6.11 painted_p95 12.69 handled_p95 2.07 work_frames_p95 0.37 lost 0 hash c707064a0747a050
branch 2 load 4.46 work_p95 6.16 painted_p95 10.78 handled_p95 2.09 work_frames_p95 0.37 lost 0 hash c707064a0747a050
main 2 load 3.75 work_p95 6.08 painted_p95 10.61 handled_p95 2.09 work_frames_p95 0.36 lost 0 hash c707064a0747a050
main 3 load 2.76 work_p95 6.01 painted_p95 10.15 handled_p95 2.04 work_frames_p95 0.36 lost 0 hash c707064a0747a050
branch 3 load 1.82 work_p95 6.19 painted_p95 10.72 handled_p95 2.11 work_frames_p95 0.37 lost 0 hash c707064a0747a050
branch 4 load 1.27 work_p95 6.03 painted_p95 10.43 handled_p95 2.01 work_frames_p95 0.36 lost 0 hash c707064a0747a050
main 4 load 1.94 work_p95 6.12 painted_p95 10.55 handled_p95 2.04 work_frames_p95 0.37 lost 0 hash c707064a0747a050
main 5 load 2.16 work_p95 6.06 painted_p95 10.19 handled_p95 2.03 work_frames_p95 0.36 lost 0 hash c707064a0747a050
branch 5 load 1.72 work_p95 6.13 painted_p95 10.67 handled_p95 2.07 work_frames_p95 0.37 lost 0 hash c707064a0747a050
branch 6 load 1.21 work_p95 6.18 painted_p95 10.57 handled_p95 2.1 work_frames_p95 0.37 lost 0 hash c707064a0747a050
main 6 load 0.86 work_p95 6.05 painted_p95 11.24 handled_p95 2.01 work_frames_p95 0.36 lost 0 hash c707064a0747a050
main 7 load 1.21 work_p95 6.14 painted_p95 10.47 handled_p95 2.0 work_frames_p95 0.37 lost 0 hash c707064a0747a050
branch 7 load 3.84 work_p95 4.17 painted_p95 13.11 handled_p95 1.23 work_frames_p95 0.25 lost 0 hash c707064a0747a050
branch 8 load 3.66 work_p95 5.26 painted_p95 10.91 handled_p95 1.48 work_frames_p95 0.32 lost 0 hash c707064a0747a050
main 8 load 3.62 work_p95 3.74 painted_p95 12.82 handled_p95 1.17 work_frames_p95 0.22 lost 0 hash c707064a0747a050
```
