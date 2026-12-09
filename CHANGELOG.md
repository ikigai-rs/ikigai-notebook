# Changelog

Every change a person running this host would notice goes here, newest first, under the release
that carries it.

## Unreleased

- The `ikigai-notebook` binary: `serve` (the default) with `--config PATH`, `--bind` and
  `--socket`, reading `notebook.http.bind`, `notebook.socket` and repeated `notebook.root` lines
  from the config home's `config.toml`. An unknown key, a missing root and a bind that is not
  loopback each refuse the start with one sentence.
- One jailed file root per `notebook.root` line at `urn:notebook:file:root:{root}:path:{path}`,
  mounted and unmounted as its line comes and goes, with no restart.
- Two doors: the owner's `0600` Unix socket, and a read-only loopback page door at
  `/file/root/{root}/path/{path}` that answers only Source.
- `sample/vault/`: six Markdown files and two org files that link to each other.
- A lock that resolves: the host depends on every module it will mount, all on the
  `ikigai-core` 0.5 line, and commits `Cargo.lock`. `ikigai-vector` is not published, so it is
  left out. Nothing runs yet.
- The repository: a workspace with one empty crate, CI, the agent rules and the accessibility
  statement. Nothing runs yet.
