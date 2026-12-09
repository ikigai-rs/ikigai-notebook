# Changelog

Every change a person running this host would notice goes here, newest first, under the release
that carries it.

## Unreleased

- Two pages in `ikigai-ui`'s page shell, themes and the page door's CSP: `/` lists each root
  and every file it holds, nested ones included, each a link; `/file/root/{root}/path/{path}`
  shows one file, Markdown rendered by `ikigai-fn`'s safe renderer and any other file as escaped
  text, so no vault file is ever answered as HTML or script. A browser's `Accept` is served.
- The roots are read-only on both doors: a Sink or Delete over the socket answers "notebook:
  the roots are read-only; writing and deleting files is not built yet."
- The page door answers only its routes (`/`, the file pages and `/ui/…`); every other path is
  404.
- The modules the lock holds are mounted in the host's kernel, which now has a Meta renderer,
  so `urn:kernel:catalog` answers. `ikigai-runtime` and `ikigai-throttle` are no longer
  dependencies: neither binds a name of its own.
- `--config` naming a file that does not exist refuses the start; the default `config.toml`
  being absent still starts with the defaults. A `[notebook]` table refuses the start. Values
  are read as TOML strings, so a trailing comment is accepted.
- `--help` prints the usage and exits 0. A refused reload is printed on stderr. A clean stop
  (Ctrl-C or `SIGTERM`) removes the socket and prints "notebook: stopped".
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
