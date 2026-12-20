# Accessibility

How this repository approaches accessibility: what it emits that people read, the standard we
aim at, the evidence that exists today and what it does not cover, the barriers we know about,
and how to report one. It is a working agreement for contributors, maintainers and coding agents.
It is not a conformance claim, an Accessibility Conformance Report or a VPAT, and it is not legal
advice.

Adapted from the [ACCESSIBILITY.md template](https://github.com/mgifford/ACCESSIBILITY.md)
(MIT).

## Project information

| Field | Value |
|---|---|
| Project | ikigai-notebook: a host for linked notes over a knowledge graph, as a Rust binary that serves pages and terminal text |
| Published at | not published: a scaffold |
| Owner | the maintainers of this repository |
| Report a barrier | [a GitHub issue](https://github.com/ikigai-rs/ikigai-notebook/issues/new) |
| Private channel | [private vulnerability reporting](https://github.com/ikigai-rs/ikigai-notebook/security/advisories/new), for anything security-sensitive |
| Target | WCAG 2.2 Level AA, for any page or terminal that presents this output |
| Status | Evaluation in progress. No conformance claim. |
| Last reviewed | 2026-12-08 |
| Next review | when the host first serves a page or prints a line |

## Commitment

People will read this host's pages in a browser, its messages in a terminal, and both through
a screen reader, and an agent will read them as data. A page that carries its meaning only in
layout, color or a symbol keeps a listener out of their own notes. So every page will work from
the keyboard alone and name what it shows, every sentence the host emits will be plain words
pinned exactly by a test, and this file will say what has not been tested.

## Scope

### In scope

One kind so far: the four person-guard refusal sentences in `person.rs` (a namespace with no
segment after its scheme, a sealed prefix inside the namespace, one enclosing it, a person space
binding a name outside it). Each is one sentence naming the fault and the fix, escapes control
characters in names, and is pinned exactly by
`refusal_sentences_are_pinned_and_escape_control_characters`. No binary and no page exist yet.
As the host adds output people read, each kind is listed here with its form and its test:

- the pages and screens it serves in a browser, composed with
  [ikigai-ui](https://github.com/ikigai-rs/ikigai-ui);
- what the binary prints in a terminal: its start banner, the sentences that refuse a bad
  configuration, and the output of its commands;
- the error sentences a page shows when a read or a write is refused.

### Not currently in scope

The person's own notes: the host shows a note's text as written and never rewrites it, so the
words, headings and link text in a note are its author's. The host is still responsible for how
it presents them (heading levels around them, link names, focus order), and that is in scope
once a page exists.

## The rules that output follows

When output arrives, it follows the rules ikigai's other hosts follow. Pages: every control
reachable and operable from the keyboard with a visible focus; headings in order; every control
and region named; no meaning carried by color alone; contrast at WCAG 2.2 AA in every theme,
under light, dark and more-contrast settings; a region that updates by itself announces the
change without stealing focus; motion honors the reduced-motion setting. Terminal text and
refusals: one sentence per refusal that names what was wrong and what to do; no meaning carried
by color, symbols or alignment alone; no terminal control characters from untrusted input;
American English.

## Conformance status

No conformance claim. There is no output to evaluate yet.

## Evidence

| Check | Result | Evidence |
|---|---|---|
| Pages checked by axe in every theme | Blocked | no page exists yet |
| Pages operated from the keyboard alone | Blocked | no page exists yet |
| Refusal sentences pinned by tests | Blocked | the crate emits no refusal yet |
| Pages and terminal text read by a screen reader | Blocked | nothing to read yet; no screen-reader session has been run |

## Known limitations

None known, because nothing is emitted yet.

## Contributor requirements

A pull request that adds output people read lists it under "In scope" above, pins it in a test,
and fills the pull request's `## Accessibility` section with a result for every check: Pass, Fail
or Blocked, with its evidence.

## Reporting a barrier

[Open an issue](https://github.com/ikigai-rs/ikigai-notebook/issues/new) and put "accessibility"
in its title. Useful details: what you were trying to do, what happened and what you expected,
whether you found a way around it, and your tools and any assistive technology, if you are
comfortable sharing them. You never need to disclose a disability.

Anything security-sensitive, or anything you would rather not post publicly, goes through
[private vulnerability reporting](https://github.com/ikigai-rs/ikigai-notebook/security/advisories/new).
If neither route works for you, say so in whichever you can reach and we will find another.

## Ownership and review

The maintainers of this repository own this file and review it whenever the crate first emits
output people read.

### Change history

- 2026-12-08: first version, for the scaffold.

## References

- [WCAG 2.2](https://www.w3.org/TR/WCAG22/)
- [ikigai-cli's ACCESSIBILITY.md](https://github.com/ikigai-rs/ikigai-cli/blob/main/ACCESSIBILITY.md), the model this file follows
