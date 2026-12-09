# ikigai-notebook

A host for linked notes over a knowledge graph, built on [ikigai](https://github.com/ikigai-rs).

Your notes stay files in folders you own: Markdown with `[[links]]`, as Obsidian and Logseq write
it, org-mode, and any other format a source declares. The host lifts each file into RDF, so a
page, a block, a link and a tag are each a resource with a name. What a note-taking tool usually
computes in private (backlinks, unlinked mentions, tags, the daily journal, a query in a page) is
here a composition of those names. The kernel caches each one and recomputes it when a file it
read changes.

Three ideas carry the design:

- **A source is a declaration, never code in the host.** A source says where its documents are,
  which lift turns one into structure, which mapping turns structure into the graph, who owns the
  truth (the files, the graph, or neither may be written), and how much authority it carries.
  Adding a source is adding a file.
- **Linked notes are a view of a knowledge graph, not a second system.** A page is a document. A
  block is a passage with an address. A `[[link]]` is a triple, and a property whose key the
  mapping knows makes it a typed one. An embed is a composition, so a changed block recomputes
  every page that embeds it.
- **One graph, read under the capability the reader holds.** Notes, books, bookmarks and code sit
  in one graph. An answer cites the passages it rests on. Where two sources disagree, both are
  shown. What a model suggests stays provisional until a person decides.

The host is a thin binary that mounts modules and adds almost nothing of its own:
[ikigai-knowledge](https://github.com/ikigai-rs/ikigai-knowledge) (sources, corpora, passages and
cited answers), [ikigai-vector](https://github.com/ikigai-rs/ikigai-vector) (similarity search),
[ikigai-markdown](https://github.com/ikigai-rs/ikigai-markdown) and
[ikigai-org](https://github.com/ikigai-rs/ikigai-org) (the lifts),
[ikigai-note](https://github.com/ikigai-rs/ikigai-note) (the names of pages, blocks and links),
[ikigai-runtime](https://github.com/ikigai-rs/ikigai-runtime) (an operator's own WebAssembly
components as lifts and visuals), [ikigai-ui](https://github.com/ikigai-rs/ikigai-ui) (pages and
screens) and [ikigai-store](https://github.com/ikigai-rs/ikigai-store) (the persistent graph).

It replaces [ikigai-cms](https://github.com/ikigai-rs/ikigai-cms) and its reading room,
[ikigai-cms-web](https://github.com/ikigai-rs/ikigai-cms-web).

Status: scaffold. This page describes the design. Nothing is built and nothing is published.

## License

MIT OR Apache-2.0.
