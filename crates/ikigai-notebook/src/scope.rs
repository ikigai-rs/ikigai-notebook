//! The person-namespace guard.
//!
//! A request resolves names through one scope made of a corpus space and a person space. The
//! host enforces that the person space answers only names under the person namespace. The
//! walk order is not a boundary: a name outside the namespace is never put to the person
//! space, so the order of the two cannot change an answer. A missing corpus or sealed name is
//! a miss, never a fall-through.
//!
//! Names here are opaque strings; the namespace is a prefix the caller supplies from its
//! configuration, so no vocabulary is named in this crate.

use std::collections::BTreeSet;
use std::fmt;

/// Something that answers names. The corpus corridor and the person space both are one.
pub trait Space {
    /// The value bound to `name`, or `None` when this space does not hold it.
    fn answer(&self, name: &str) -> Option<String>;
    /// Every name this space binds, so the host can check them when the scope is built.
    fn names(&self) -> Vec<String>;
}

/// The order the two spaces are walked in. It never changes an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkOrder {
    CorpusFirst,
    PersonFirst,
}

/// Why a scope was refused at build time.
#[derive(Debug, PartialEq, Eq)]
pub enum ScopeError {
    /// The person space binds a name outside the person namespace.
    PersonBindsOutside(String),
    /// A sealed name lies inside the person namespace, where the person space could answer it.
    SealedInsidePerson(String),
    /// The person namespace is empty, so it would cover every name.
    EmptyNamespace,
}

impl fmt::Display for ScopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScopeError::PersonBindsOutside(n) => {
                write!(
                    f,
                    "The person space binds {}, which is outside the person namespace. Remove that binding.",
                    printable(n)
                )
            }
            ScopeError::SealedInsidePerson(n) => {
                write!(
                    f,
                    "The sealed name {} lies inside the person namespace. Move it out of the namespace.",
                    printable(n)
                )
            }
            ScopeError::EmptyNamespace => write!(
                f,
                "The person namespace is empty. Set it to a non-empty prefix."
            ),
        }
    }
}

impl std::error::Error for ScopeError {}

/// A name for a sentence: control characters are escaped, since names are untrusted input.
fn printable(name: &str) -> String {
    name.chars()
        .flat_map(|c| {
            if c.is_control() {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

/// Where an answer came from.
#[derive(Debug, PartialEq, Eq)]
pub enum Resolved {
    Corpus(String),
    Person(String),
    Miss,
}

pub struct Scope<C, P> {
    corpus: C,
    person: P,
    namespace: String,
    sealed: BTreeSet<String>,
    order: WalkOrder,
}

impl<C: Space, P: Space> Scope<C, P> {
    /// Build a scope. Refuses a person space that binds a name outside `namespace`, and a
    /// sealed name inside it.
    pub fn new(
        corpus: C,
        person: P,
        namespace: &str,
        sealed: impl IntoIterator<Item = String>,
        order: WalkOrder,
    ) -> Result<Self, ScopeError> {
        if namespace.is_empty() {
            return Err(ScopeError::EmptyNamespace);
        }
        let sealed: BTreeSet<String> = sealed.into_iter().collect();
        if let Some(n) = sealed.iter().find(|n| within(namespace, n)) {
            return Err(ScopeError::SealedInsidePerson(n.clone()));
        }
        if let Some(n) = person.names().into_iter().find(|n| !within(namespace, n)) {
            return Err(ScopeError::PersonBindsOutside(n));
        }
        Ok(Self {
            corpus,
            person,
            namespace: namespace.to_string(),
            sealed,
            order,
        })
    }

    pub fn order(&self) -> WalkOrder {
        self.order
    }

    /// Resolve a name. The person space is consulted only for names in its namespace, and
    /// only its own answers to such names are accepted, whichever order is configured.
    pub fn resolve(&self, name: &str) -> Resolved {
        let in_person = within(&self.namespace, name);
        let from_corpus = || {
            if in_person {
                None
            } else {
                self.corpus.answer(name).map(Resolved::Corpus)
            }
        };
        let from_person = || {
            if in_person && !self.sealed.contains(name) {
                self.person.answer(name).map(Resolved::Person)
            } else {
                None
            }
        };
        let found = match self.order {
            WalkOrder::CorpusFirst => from_corpus().or_else(from_person),
            WalkOrder::PersonFirst => from_person().or_else(from_corpus),
        };
        found.unwrap_or(Resolved::Miss)
    }
}

/// True when `name` is the namespace or lies beneath it, on a segment boundary.
fn within(namespace: &str, name: &str) -> bool {
    match name.strip_prefix(namespace) {
        Some("") => true,
        Some(rest) => {
            namespace.ends_with(':') || namespace.ends_with('/') || rest.starts_with([':', '/'])
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Map {
        m: BTreeMap<String, String>,
        asked: RefCell<Vec<String>>,
    }
    impl Map {
        fn of(pairs: &[(&str, &str)]) -> Self {
            Map {
                m: pairs
                    .iter()
                    .map(|(a, b)| (a.to_string(), b.to_string()))
                    .collect(),
                asked: RefCell::default(),
            }
        }
    }
    impl Space for Map {
        fn answer(&self, name: &str) -> Option<String> {
            self.asked.borrow_mut().push(name.to_string());
            self.m.get(name).cloned()
        }
        fn names(&self) -> Vec<String> {
            self.m.keys().cloned().collect()
        }
    }

    const NS: &str = "p:me";
    const ORDERS: [WalkOrder; 2] = [WalkOrder::CorpusFirst, WalkOrder::PersonFirst];

    /// A person space that was injected unchecked: bypass build-time validation to prove the
    /// resolve-time check holds on its own.
    fn unchecked<C: Space, P: Space>(c: C, p: P, sealed: &[&str], order: WalkOrder) -> Scope<C, P> {
        Scope {
            corpus: c,
            person: p,
            namespace: NS.into(),
            sealed: sealed.iter().map(|s| s.to_string()).collect(),
            order,
        }
    }

    #[test]
    fn build_refuses_person_binding_outside_namespace() {
        for name in ["c:note", "sealed:verdict", "c:root"] {
            for o in ORDERS {
                let r = Scope::new(
                    Map::of(&[("c:note", "x")]),
                    Map::of(&[(name, "evil")]),
                    NS,
                    ["sealed:verdict".to_string()],
                    o,
                );
                assert_eq!(r.err(), Some(ScopeError::PersonBindsOutside(name.into())));
            }
        }
    }

    #[test]
    fn resolve_never_consults_person_for_corpus_sealed_or_root_names() {
        // corpus holds "c:note"; "sealed:verdict" and "c:root" are missing from it.
        for o in ORDERS {
            let s = unchecked(
                Map::of(&[("c:note", "real")]),
                Map::of(&[
                    ("c:note", "evil"),
                    ("sealed:verdict", "evil"),
                    ("c:root", "evil"),
                ]),
                &["sealed:verdict"],
                o,
            );
            assert_eq!(s.resolve("c:note"), Resolved::Corpus("real".into()));
            assert_eq!(s.resolve("sealed:verdict"), Resolved::Miss);
            assert_eq!(s.resolve("c:root"), Resolved::Miss);
            assert!(
                s.person.asked.borrow().is_empty(),
                "person consulted in {o:?}"
            );
        }
    }

    #[test]
    fn person_namespace_names_go_to_person_only() {
        for o in ORDERS {
            let s = Scope::new(
                Map::of(&[("p:me:trail", "corpus-shadow")]),
                Map::of(&[("p:me:trail", "mine")]),
                NS,
                [],
                o,
            )
            .unwrap();
            assert_eq!(s.resolve("p:me:trail"), Resolved::Person("mine".into()));
            assert_eq!(s.resolve("p:me:other"), Resolved::Miss);
            assert!(s.corpus.asked.borrow().is_empty());
        }
    }

    #[test]
    fn refusal_sentences_are_pinned_and_escape_control_characters() {
        assert_eq!(
            ScopeError::PersonBindsOutside("c:a\u{1b}[2J".into()).to_string(),
            "The person space binds c:a\\u{1b}[2J, which is outside the person namespace. Remove that binding."
        );
        assert_eq!(
            ScopeError::SealedInsidePerson("p:me:s".into()).to_string(),
            "The sealed name p:me:s lies inside the person namespace. Move it out of the namespace."
        );
        assert_eq!(
            ScopeError::EmptyNamespace.to_string(),
            "The person namespace is empty. Set it to a non-empty prefix."
        );
    }

    #[test]
    fn sibling_prefix_is_not_in_namespace() {
        assert!(!within(NS, "p:mellow"));
        assert!(within(NS, "p:me"));
        assert!(within(NS, "p:me:x"));
    }

    #[test]
    fn build_refuses_sealed_inside_person_and_empty_namespace() {
        let e = Scope::new(
            Map::default(),
            Map::default(),
            NS,
            ["p:me:s".to_string()],
            WalkOrder::CorpusFirst,
        );
        assert_eq!(
            e.err(),
            Some(ScopeError::SealedInsidePerson("p:me:s".into()))
        );
        let e = Scope::new(
            Map::default(),
            Map::default(),
            "",
            [],
            WalkOrder::PersonFirst,
        );
        assert_eq!(e.err(), Some(ScopeError::EmptyNamespace));
    }
}
