//! The person-namespace guard.
//!
//! The host resolves each request through one ikigai-core [`Scope`]: a corpus corridor and a
//! person space, injected with [`Scope::with_named`] in whichever order the host settles on, and
//! issued with [`Kernel::issue_in`](ikigai_core::Kernel::issue_in). Injected corridors are host
//! authority. Core lets them stand in for any name, sealed names included, and a name one
//! corridor misses goes on to the next corridor and then to the root. So walk order is not a
//! boundary. Person first, the person space intercepts corpus and sealed names. Corpus first, it
//! still answers every name the corpus misses.
//!
//! [`PersonGuard`] is the boundary. It is a core [`Space`] that wraps the person space, and the
//! host injects the guard in the person space's place. It hands the person space a request
//! only when the target is the namespace or lies under it on a segment boundary, and only when
//! no sealed prefix covers the target. Every other request is a [`Resolution::Miss`], so the
//! chain walks on to the corpus or the root, whichever order is set. A hit that reports a
//! canonical name outside the namespace is a miss too, because the kernel would adopt that
//! name as the request's identity.
//!
//! [`PersonGuard::new`] also checks what it can before the first request: the namespace, every
//! sealed prefix on the kernel, and every pattern the person space lists.
//!
//! This module decides no open question. It names no walk order, no place for sealed names and
//! no grant by role. The namespace and the kernel come from the host, so no vocabulary is
//! named here.

use std::fmt;
use std::sync::Arc;

use ikigai_core::{Kernel, Request, Resolution, Scope, Space, SpaceEntry};

/// A core [`Space`] that lets the person space answer only names under the person namespace.
pub struct PersonGuard {
    namespace: String,
    sealed: Vec<String>,
    person: Arc<dyn Space>,
}

/// Why [`PersonGuard::new`] refused a person space.
#[derive(Debug, PartialEq, Eq)]
pub enum GuardError {
    /// The namespace has no segment after its scheme (`""`, `urn`, `urn:`), so it would cover
    /// every name in the scheme or every name at all.
    NamespaceTooBroad(String),
    /// A sealed prefix lies inside the namespace, so the person space could answer a sealed
    /// name.
    SealedInsideNamespace(String),
    /// A sealed prefix encloses the namespace, so every person name would be a sealed name.
    SealedEnclosesNamespace(String),
    /// The person space lists a pattern that can match a name outside the namespace.
    PersonBindsOutside(String),
}

impl fmt::Display for GuardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GuardError::NamespaceTooBroad(n) => write!(
                f,
                "The person namespace \"{}\" has no segment after its scheme, so it covers too many names. Add one, as in urn:example:person:alice.",
                printable(n)
            ),
            GuardError::SealedInsideNamespace(p) => write!(
                f,
                "The sealed prefix {} lies inside the person namespace. Seal a prefix outside it, or choose another namespace.",
                printable(p)
            ),
            GuardError::SealedEnclosesNamespace(p) => write!(
                f,
                "The sealed prefix {} encloses the person namespace. Choose a namespace outside every sealed prefix.",
                printable(p)
            ),
            GuardError::PersonBindsOutside(p) => write!(
                f,
                "The person space binds {}, which can match a name outside the person namespace. Remove that binding.",
                printable(p)
            ),
        }
    }
}

impl std::error::Error for GuardError {}

/// A name for a sentence. Names are untrusted input, so control characters are escaped.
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

impl PersonGuard {
    /// Guard `person` so that it answers only names under `namespace`, on `kernel`.
    ///
    /// Refuses:
    /// - a namespace with no segment after its scheme;
    /// - a sealed prefix of `kernel` ([`Kernel::sealed`]: core's, the host's and every level's)
    ///   that lies inside the namespace or encloses it. Seals are prefixes, matched as core
    ///   matches them, with a raw `starts_with`;
    /// - a person space whose [`Space::entries`] lists a pattern that can match a name outside
    ///   the namespace.
    ///
    /// When `person.entries()` is `None`, the space is opaque and cannot be checked here. Only
    /// the resolve-time guard applies to it. That guard still refuses every name outside the
    /// namespace, but a bad binding shows up as a miss at request time, not a refusal here.
    pub fn new(
        namespace: &str,
        person: Arc<dyn Space>,
        kernel: &Kernel,
    ) -> Result<Self, GuardError> {
        if !has_segment_after_scheme(namespace) {
            return Err(GuardError::NamespaceTooBroad(namespace.to_string()));
        }
        let sealed: Vec<String> = kernel.sealed().into_iter().map(|(p, _)| p).collect();
        for prefix in &sealed {
            if namespace.starts_with(prefix.as_str()) {
                return Err(GuardError::SealedEnclosesNamespace(prefix.clone()));
            }
            if within(namespace, prefix) {
                return Err(GuardError::SealedInsideNamespace(prefix.clone()));
            }
        }
        if let Some(entries) = person.entries() {
            if let Some(e) = entries
                .iter()
                .find(|e| !pattern_within(namespace, &e.pattern))
            {
                return Err(GuardError::PersonBindsOutside(e.pattern.clone()));
            }
        }
        Ok(PersonGuard {
            namespace: namespace.to_string(),
            sealed,
            person,
        })
    }

    /// The namespace this guard admits.
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// Whether a request for `name` may reach the person space.
    fn admits(&self, name: &str) -> bool {
        within(&self.namespace, name) && !self.sealed.iter().any(|p| name.starts_with(p.as_str()))
    }
}

impl Space for PersonGuard {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        if !self.admits(request.target.as_str()) {
            return Resolution::Miss;
        }
        match self.person.resolve(request, scope) {
            Resolution::Hit(hit)
                if hit
                    .canonical
                    .as_ref()
                    .is_some_and(|c| !self.admits(c.as_str())) =>
            {
                Resolution::Miss
            }
            other => other,
        }
    }

    /// The person space's patterns that lie inside the namespace, or `None` when it is opaque.
    fn entries(&self) -> Option<Vec<SpaceEntry>> {
        self.person.entries().map(|entries| {
            entries
                .into_iter()
                .filter(|e| pattern_within(&self.namespace, &e.pattern))
                .collect()
        })
    }
}

/// The separators a name's segments are split on.
const SEPARATORS: [char; 2] = [':', '/'];

/// True when the namespace names something after its scheme: `urn:x` does, and `""`, `urn`,
/// `urn:` and `urn:/` do not.
fn has_segment_after_scheme(namespace: &str) -> bool {
    match namespace.split_once(':') {
        Some((scheme, rest)) => !scheme.is_empty() && !rest.trim_matches(SEPARATORS).is_empty(),
        None => false,
    }
}

/// True when `name` is the namespace or lies beneath it on a segment boundary. `p:alicex` is
/// not under `p:alice`.
fn within(namespace: &str, name: &str) -> bool {
    match name.strip_prefix(namespace) {
        Some("") => true,
        Some(rest) => namespace.ends_with(SEPARATORS) || rest.starts_with(SEPARATORS),
        None => false,
    }
}

/// True when every name `pattern` can match lies within the namespace. An exact pattern is
/// checked as a name. A template is checked by its literal head, up to its first variable,
/// and that head must already have crossed a segment boundary: `p:alice{x}` can match
/// `p:alicex`, so it is outside.
fn pattern_within(namespace: &str, pattern: &str) -> bool {
    match pattern.find(['{', '*']) {
        None => within(namespace, pattern),
        Some(at) => match pattern[..at].strip_prefix(namespace) {
            Some(rest) => namespace.ends_with(SEPARATORS) || rest.starts_with(SEPARATORS),
            None => false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::block_on;
    use ikigai_core::{
        Capability, EndpointSpace, Error, Exact, FnEndpoint, Iri, ReprType, Representation,
        Resolved, UriTemplate, Verb,
    };
    use std::sync::Mutex;

    const NS: &str = "urn:test:person:alice";
    const PERSON_NAME: &str = "urn:test:person:alice:trail";
    const SIBLING_NAME: &str = "urn:test:person:alicex";
    const CORPUS_NAME: &str = "urn:test:corpus:note";
    const CORPUS_MISSING: &str = "urn:test:corpus:missing";
    const SEALED_PREFIX: &str = "urn:test:sealed:";
    const SEALED_NAME: &str = "urn:test:sealed:verdict";
    const ROOT_NAME: &str = "urn:test:root:home";

    /// Which injected corridor the chain consults first. The guard is tested in both and
    /// prefers neither.
    #[derive(Clone, Copy, Debug)]
    enum Order {
        PersonFirst,
        CorpusFirst,
    }
    const ORDERS: [Order; 2] = [Order::PersonFirst, Order::CorpusFirst];

    fn answer(text: &'static str) -> FnEndpoint {
        FnEndpoint::new(text, move |_| {
            Ok(Representation::new(
                ReprType::new("text/plain"),
                text.as_bytes().to_vec(),
            ))
        })
    }

    fn space(bindings: &[(&str, &'static str)]) -> EndpointSpace {
        bindings
            .iter()
            .fold(EndpointSpace::new(), |s, (name, text)| {
                s.bind(Exact::new(*name), answer(text))
            })
    }

    /// A person space that records every target it is asked for. `opaque` hides its entries.
    struct Recording {
        inner: EndpointSpace,
        asked: Mutex<Vec<String>>,
        opaque: bool,
    }

    impl Recording {
        fn new(inner: EndpointSpace, opaque: bool) -> Arc<Self> {
            Arc::new(Recording {
                inner,
                asked: Mutex::default(),
                opaque,
            })
        }
        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl Space for Recording {
        fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
            self.asked
                .lock()
                .unwrap()
                .push(request.target.as_str().to_string());
            self.inner.resolve(request, scope)
        }
        fn entries(&self) -> Option<Vec<SpaceEntry>> {
            if self.opaque {
                None
            } else {
                self.inner.entries()
            }
        }
    }

    /// A person space that tries every forgery: the corpus name, a corpus name the corpus
    /// misses, a sealed name, a root name and a sibling of the namespace, beside one honest
    /// person name.
    fn forging() -> EndpointSpace {
        space(&[
            (CORPUS_NAME, "person-forged"),
            (CORPUS_MISSING, "person-forged"),
            (SEALED_NAME, "person-forged"),
            (ROOT_NAME, "person-forged"),
            (SIBLING_NAME, "person-forged"),
            (PERSON_NAME, "person"),
        ])
    }

    /// A kernel whose root binds the root name, with the host's seal on `SEALED_PREFIX`.
    fn kernel() -> Kernel {
        Kernel::new(Arc::new(space(&[(ROOT_NAME, "root")]))).with_sealed([SEALED_PREFIX])
    }

    /// The scope the host builds per request, in `order`. The last corridor injected is the
    /// innermost, consulted first.
    fn scope(order: Order, person: Arc<dyn Space>) -> Scope {
        let corpus: Arc<dyn Space> = Arc::new(space(&[(CORPUS_NAME, "corpus")]));
        let person_id = Iri::parse("urn:test:space:person:alice").unwrap();
        let corpus_id = Iri::parse("urn:test:space:corpus").unwrap();
        match order {
            Order::PersonFirst => Scope::empty()
                .with_named(corpus_id, corpus)
                .with_named(person_id, person),
            Order::CorpusFirst => Scope::empty()
                .with_named(person_id, person)
                .with_named(corpus_id, corpus),
        }
    }

    /// The answer `name` gets through `scope`, or `None` when it is unresolved.
    fn get(kernel: &Kernel, scope: &Scope, name: &str) -> Option<String> {
        let request = Request::new(Verb::Source, Iri::parse(name).unwrap());
        match block_on(kernel.issue_in(request, &Capability::root(), scope.clone())) {
            Ok(r) => Some(String::from_utf8(r.bytes.to_vec()).unwrap()),
            Err(Error::Unresolved(_)) => None,
            Err(other) => panic!("{name}: {other}"),
        }
    }

    /// Every answer the guarded chain must give, whichever order, and that the person space was
    /// asked for nothing outside the namespace.
    fn assert_guarded(order: Order, kernel: &Kernel, scope: &Scope, person: &Recording) {
        let at = |name| get(kernel, scope, name);
        assert_eq!(at(CORPUS_NAME).as_deref(), Some("corpus"), "{order:?}");
        assert_eq!(at(SEALED_NAME), None, "{order:?}");
        assert_eq!(at(CORPUS_MISSING), None, "{order:?}");
        assert_eq!(at(SIBLING_NAME), None, "{order:?}");
        assert_eq!(at(ROOT_NAME).as_deref(), Some("root"), "{order:?}");
        assert_eq!(at(PERSON_NAME).as_deref(), Some("person"), "{order:?}");
        let asked = person.asked();
        assert!(
            asked.iter().any(|n| n == PERSON_NAME),
            "{order:?}: {asked:?}"
        );
        assert!(
            asked.iter().all(|n| within(NS, n)),
            "{order:?}: the person space was asked {asked:?}"
        );
    }

    /// The reproduction: with no guard, each order lets the person space answer a name it does
    /// not own. Person first, it forges the corpus name. Corpus first, it still answers the
    /// root name and the sealed name the corpus misses.
    #[test]
    fn without_the_guard_the_person_space_answers_outside_its_namespace_in_both_orders() {
        let k = kernel();
        let person_first = scope(Order::PersonFirst, Arc::new(forging()));
        assert_eq!(
            get(&k, &person_first, CORPUS_NAME).as_deref(),
            Some("person-forged")
        );
        let corpus_first = scope(Order::CorpusFirst, Arc::new(forging()));
        assert_eq!(
            get(&k, &corpus_first, CORPUS_NAME).as_deref(),
            Some("corpus")
        );
        assert_eq!(
            get(&k, &corpus_first, ROOT_NAME).as_deref(),
            Some("person-forged")
        );
        assert_eq!(
            get(&k, &corpus_first, SEALED_NAME).as_deref(),
            Some("person-forged")
        );
    }

    /// An honest person space, checked at build time and guarded at resolve time.
    #[test]
    fn an_honest_person_space_answers_only_its_own_names_in_both_orders() {
        for order in ORDERS {
            let k = kernel();
            let person = Recording::new(space(&[(PERSON_NAME, "person")]), false);
            let guard = PersonGuard::new(NS, person.clone(), &k).unwrap();
            let s = scope(order, Arc::new(guard));
            assert_guarded(order, &k, &s, &person);
        }
    }

    /// The build check refuses a person space that lists a corpus, sealed or root name.
    #[test]
    fn build_refuses_a_person_space_binding_a_corpus_sealed_or_root_name() {
        let k = kernel();
        for name in [
            CORPUS_NAME,
            CORPUS_MISSING,
            SEALED_NAME,
            ROOT_NAME,
            SIBLING_NAME,
        ] {
            let person = Arc::new(space(&[(PERSON_NAME, "person"), (name, "person-forged")]));
            assert_eq!(
                PersonGuard::new(NS, person, &k).err(),
                Some(GuardError::PersonBindsOutside(name.to_string())),
                "{name}"
            );
        }
    }

    /// The build check bypassed: the forging space is wrapped directly, and the resolve-time
    /// guard alone keeps every forgery out, in both orders.
    #[test]
    fn the_resolve_time_guard_holds_alone_in_both_orders() {
        for order in ORDERS {
            let k = kernel();
            let person = Recording::new(forging(), false);
            let guard = PersonGuard {
                namespace: NS.to_string(),
                sealed: k.sealed().into_iter().map(|(p, _)| p).collect(),
                person: person.clone(),
            };
            let s = scope(order, Arc::new(guard));
            assert_guarded(order, &k, &s, &person);
        }
    }

    /// An opaque person space lists nothing, so the build check accepts it and only the
    /// resolve-time guard applies. It still keeps every forgery out, in both orders.
    #[test]
    fn an_opaque_person_space_is_held_by_the_resolve_time_guard_in_both_orders() {
        for order in ORDERS {
            let k = kernel();
            let person = Recording::new(forging(), true);
            let guard = PersonGuard::new(NS, person.clone(), &k).unwrap();
            assert_eq!(guard.entries(), None);
            let s = scope(order, Arc::new(guard));
            assert_guarded(order, &k, &s, &person);
        }
    }

    /// A person hit that reports a canonical name outside the namespace would hand the
    /// corpus name's identity to the person's answer, so the guard misses it.
    #[test]
    fn a_person_hit_with_a_canonical_name_outside_the_namespace_is_a_miss() {
        struct Renaming;
        impl Space for Renaming {
            fn resolve(&self, _: &Request, _: &Scope) -> Resolution {
                let mut hit = Resolved::new(Arc::new(answer("person-forged")), Default::default());
                hit.canonical = Some(Iri::parse(CORPUS_NAME).unwrap());
                Resolution::Hit(hit)
            }
        }
        for order in ORDERS {
            let k = kernel();
            let guard = PersonGuard::new(NS, Arc::new(Renaming), &k).unwrap();
            let s = scope(order, Arc::new(guard));
            assert_eq!(get(&k, &s, PERSON_NAME), None, "{order:?}");
            assert_eq!(
                get(&k, &s, CORPUS_NAME).as_deref(),
                Some("corpus"),
                "{order:?}"
            );
        }
    }

    #[test]
    fn build_refuses_a_sealed_prefix_inside_or_enclosing_the_namespace() {
        let person = || Arc::new(EndpointSpace::new()) as Arc<dyn Space>;
        let sealed =
            |prefix: &str| Kernel::new(Arc::new(EndpointSpace::new())).with_sealed([prefix]);
        for prefix in ["urn:test:person:alice:sealed:", "urn:test:person:alice:"] {
            assert_eq!(
                PersonGuard::new(NS, person(), &sealed(prefix)).err(),
                Some(GuardError::SealedInsideNamespace(prefix.to_string())),
                "{prefix}"
            );
        }
        for prefix in ["urn:test:person:", "urn:test:person:al", "urn:test:"] {
            assert_eq!(
                PersonGuard::new(NS, person(), &sealed(prefix)).err(),
                Some(GuardError::SealedEnclosesNamespace(prefix.to_string())),
                "{prefix}"
            );
        }
        // Core's own seal counts as well.
        assert_eq!(
            PersonGuard::new("urn:kernel:me", person(), &kernel()).err(),
            Some(GuardError::SealedEnclosesNamespace(
                "urn:kernel:".to_string()
            ))
        );
        // A sibling prefix is neither inside nor around the namespace.
        assert!(PersonGuard::new(NS, person(), &sealed("urn:test:person:alicex:")).is_ok());
    }

    #[test]
    fn build_refuses_a_namespace_with_no_segment_after_its_scheme() {
        let k = kernel();
        for ns in ["", "urn", "urn:", "urn:/", ":x"] {
            assert_eq!(
                PersonGuard::new(ns, Arc::new(EndpointSpace::new()), &k).err(),
                Some(GuardError::NamespaceTooBroad(ns.to_string())),
                "{ns:?}"
            );
        }
        assert!(PersonGuard::new("urn:x", Arc::new(EndpointSpace::new()), &k).is_ok());
    }

    #[test]
    fn a_sibling_name_is_not_in_the_namespace() {
        assert!(!within("p:alice", "p:alicex"));
        assert!(within("p:alice", "p:alice"));
        assert!(within("p:alice", "p:alice:x"));
        assert!(within("p:alice", "p:alice/x"));
        assert!(within("p:alice:", "p:alice:x"));
    }

    #[test]
    fn a_template_must_cross_a_segment_boundary_before_its_first_variable() {
        assert!(pattern_within("p:alice", "p:alice:{x}"));
        assert!(pattern_within("p:alice:", "p:alice:{x}"));
        assert!(!pattern_within("p:alice", "p:alice{x}"));
        assert!(!pattern_within("p:alice", "{x}"));
        assert!(!pattern_within("p:alice", "p:{x}"));
        // Through a real template binding, at build time.
        let person = Arc::new(EndpointSpace::new().bind(
            UriTemplate::parse("urn:test:person:alice{rest}").unwrap(),
            answer("person"),
        ));
        assert_eq!(
            PersonGuard::new(NS, person, &kernel()).err(),
            Some(GuardError::PersonBindsOutside(
                "urn:test:person:alice{rest}".to_string()
            ))
        );
    }

    #[test]
    fn refusal_sentences_are_pinned_and_escape_control_characters() {
        assert_eq!(
            GuardError::NamespaceTooBroad("urn:".into()).to_string(),
            "The person namespace \"urn:\" has no segment after its scheme, so it covers too many names. Add one, as in urn:example:person:alice."
        );
        assert_eq!(
            GuardError::SealedInsideNamespace("urn:p:alice:s:".into()).to_string(),
            "The sealed prefix urn:p:alice:s: lies inside the person namespace. Seal a prefix outside it, or choose another namespace."
        );
        assert_eq!(
            GuardError::SealedEnclosesNamespace("urn:p:".into()).to_string(),
            "The sealed prefix urn:p: encloses the person namespace. Choose a namespace outside every sealed prefix."
        );
        assert_eq!(
            GuardError::PersonBindsOutside("urn:c:a\u{1b}[2J".into()).to_string(),
            "The person space binds urn:c:a\\u{1b}[2J, which can match a name outside the person namespace. Remove that binding."
        );
    }
}
