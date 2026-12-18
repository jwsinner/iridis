# Fault fixtures

Spec §11.1 item 9 (ticket A-03). Inputs that must fail cleanly. Behaviour under these
faults is asserted by the owning crates' tests; this directory holds the inputs that are
files.

| Path | Fault | Expected |
|---|---|---|
| `lsp/valid.bin` | a well-formed frame (control) | parsed |
| `lsp/no_header.bin` | body without `Content-Length` | protocol error, connection reset |
| `lsp/bad_length.bin` | non-numeric `Content-Length` | protocol error |
| `lsp/duplicate_length.bin` | two `Content-Length` headers | protocol error |
| `lsp/lf_only_header.bin` | `\n` instead of `\r\n` | protocol error |
| `lsp/truncated_body.bin` | length larger than the bytes that follow (EOF) | error at EOF, no hang |
| `lsp/bad_json.bin` | correct length, invalid JSON | message-level error, stream continues |
| `lsp/invalid_utf8.bin` | invalid UTF-8 inside a string | message-level error |
| `lsp/wrong_version.bin` | `"jsonrpc": "1.0"` | rejected message |
| `lsp/unknown_header.bin` | `Content-Type` and an unknown header | parsed (headers ignored) |
| `lsp/coalesced_and_partial.bin` | two frames in one read, then a partial header | two messages, then waits |
| `test_compile_error/` | a test file that doesn't compile (undefined function) | test compilation failure reported, not a crash |
| `deps_fail/` | a dep that doesn't exist and a `path:` dep that is missing | dependency install failure reported |
| `huge_output/` | a test printing `HUGE_LINES` lines (default 200,000, ≈ 20 MB) | output bounded in the UI, job stays responsive |
| `out_of_window/` | `.tool-versions` and `elixir:` requirement outside the toolchain window | reported as outside the window (A-08) |

Helper crash, delayed LSP responses, canceled jobs and document-hash mismatches are made by
the tests themselves (`ide-runtime`, `ide-lsp`, `ide-proc`, `ide-doc`), not by files.
