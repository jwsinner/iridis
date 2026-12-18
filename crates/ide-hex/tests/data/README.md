# ide-hex test data

- `hex/`: hex.pm API responses recorded once on 2026-12-18 with a generic User-Agent
  (`iridis/0.0.1`), replayed by `RecordedTransport::from_dir` (`index.json` maps URL →
  status, ETag, file). Package metadata as published by the packages' authors on hex.pm;
  `owners`, `publisher`, `maintainers`, `oidc_claims` (publishing account), e-mail and username fields were removed before
  saving. Re-record only when hex.pm's API changes shape; tests pin today's values
  (versions, snippets).
- `hexpm.mix.lock`: the `mix.lock` of hexpm (https://github.com/hexpm/hexpm, Apache-2.0)
  at commit `3403e0a`, the `phoenix-with-deps` fixture (ADR 0180): a real lock in the
  format Mix writes, Hex and Git entries.
