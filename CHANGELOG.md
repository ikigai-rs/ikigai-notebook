# Changelog

Every change a person running this host would notice goes here, newest first, under the release
that carries it.

## Unreleased

- The repository: a workspace with one empty crate, CI, the agent rules and the accessibility
  statement. Nothing runs yet.
- The person-namespace guard, `PersonGuard`: an ikigai-core `Space` the host injects in the
  person space's place in each request's scope. It hands the person space only names under the
  person namespace, on a segment boundary and outside every sealed prefix, and misses the rest, so
  the chain walks on to the corpus or the root whichever corridor is injected first. Its
  constructor refuses a namespace with no segment after its scheme, a sealed prefix inside or
  around the namespace, and a person space that lists a binding outside it.
