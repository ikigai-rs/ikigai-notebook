# Changelog

Every change a person running this host would notice goes here, newest first, under the release
that carries it.

## Unreleased

- A lock that resolves: the host depends on every module it will mount, all on the
  `ikigai-core` 0.5 line, and commits `Cargo.lock`. `ikigai-vector` is not published, so it is
  left out. Nothing runs yet.
- The repository: a workspace with one empty crate, CI, the agent rules and the accessibility
  statement. Nothing runs yet.
