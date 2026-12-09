//! `ikigai-notebook`: a host for linked notes over a knowledge graph.
//!
//! The host is thin. It reads flat `notebook.` keys from the config home, mounts one jailed
//! `ikigai-fs` endpoint per configured root at `urn:notebook:file:root:{root}:path:{path}`
//! (the only names it answers for itself), and binds two doors: the owner's `0600` Unix socket
//! (`ikigai-ipc`) and a read-only loopback page door (`ikigai-web`).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use ikigai_core::{
    Bindings, Capability, EndpointSpace, Grammar, Iri, Request, Resolution, Scope, Space, Verb,
};

/// The prefix every key this host reads carries in the shared `config.toml`.
pub const KEY_PREFIX: &str = "notebook.";

/// The page door's address when the configuration names none.
pub const DEFAULT_BIND: &str = "127.0.0.1:1070";

/// The one named capability every page-door request runs under.
pub const ANONYMOUS_PRINCIPAL: &str = "urn:notebook:principal:anonymous";

/// The host's configuration, read from the config file with the flags laid over it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The page door's address (loopback only in this release).
    pub bind: SocketAddr,
    /// Where the owner's socket is bound.
    pub socket: PathBuf,
    /// Each root by name, in the order the file names them.
    pub roots: Vec<(String, PathBuf)>,
}

/// What the command line can set; each `Some` wins over the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flags {
    pub config: Option<PathBuf>,
    pub bind: Option<String>,
    pub socket: Option<PathBuf>,
}

/// Parse the arguments after the program name. `serve` is the default command.
pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Flags, String> {
    let mut flags = Flags::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .ok_or_else(|| format!("notebook: the flag `{name}` needs a value after it."))
        };
        match arg.as_str() {
            "serve" => {}
            "--config" => flags.config = Some(PathBuf::from(value("--config")?)),
            "--bind" => flags.bind = Some(value("--bind")?),
            "--socket" => flags.socket = Some(PathBuf::from(value("--socket")?)),
            other => {
                return Err(format!(
                    "notebook: `{other}` is not a command or flag; use `serve`, `--config PATH`, `--bind ADDR` or `--socket PATH`."
                ))
            }
        }
    }
    Ok(flags)
}

/// The config file read when `--config` names none: `config.toml` in the config home.
pub fn default_config_path() -> Option<PathBuf> {
    ikigai_core::config::config_home().map(|home| home.join("config.toml"))
}

/// One `notebook.` line of the config file: its key, value and 1-based line number.
struct Line {
    key: String,
    value: String,
    number: usize,
}

/// The `notebook.` lines of `text`. Other prefixes belong to other hosts sharing the
/// config home and are skipped.
fn notebook_lines(text: &str, path: &Path) -> Result<Vec<Line>, String> {
    let mut lines = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let number = index + 1;
        let line = raw.trim();
        if !line.starts_with(KEY_PREFIX) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!(
                "notebook: line {number} of {} has no `=`; write it as `key = \"value\"`.",
                path.display()
            ));
        };
        let value = value.trim();
        let Some(value) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else {
            return Err(format!(
                "notebook: line {number} of {} has a value that is not in double quotes; write it as `key = \"value\"`.",
                path.display()
            ));
        };
        lines.push(Line {
            key: key.trim().to_string(),
            value: value.to_string(),
            number,
        });
    }
    Ok(lines)
}

/// Expand a leading `~/` against the home directory.
fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

/// Read the configuration at `path` and lay `flags` over it. Every refusal is one sentence.
pub fn load(path: &Path, flags: &Flags) -> Result<Config, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("notebook: cannot read {}: {e}.", path.display())),
    };
    let home = path.parent().unwrap_or(Path::new("."));
    let mut bind = DEFAULT_BIND.to_string();
    let mut socket = home.join("notebook.sock");
    let mut roots: Vec<(String, PathBuf)> = Vec::new();
    for line in notebook_lines(&text, path)? {
        match line.key.as_str() {
            "notebook.http.bind" => bind = line.value,
            "notebook.socket" => socket = expand_home(&line.value),
            "notebook.root" => {
                let Some((name, dir)) = line.value.split_once('=') else {
                    return Err(format!(
                        "notebook: line {} of {} sets `notebook.root` without a name; write it as `notebook.root = \"name=path\"`.",
                        line.number,
                        path.display()
                    ));
                };
                let name = name.trim();
                let valid = !name.is_empty()
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
                if !valid {
                    return Err(format!(
                        "notebook: line {} of {} names the root `{name}`; a root name uses only letters, digits, `-` and `_`.",
                        line.number,
                        path.display()
                    ));
                }
                if roots.iter().any(|(n, _)| n == name) {
                    return Err(format!(
                        "notebook: line {} of {} names the root `{name}` a second time; give each root its own name.",
                        line.number,
                        path.display()
                    ));
                }
                roots.push((name.to_string(), expand_home(dir.trim())));
            }
            other => {
                return Err(format!(
                    "notebook: line {} of {} sets the unknown key `{other}`; remove it or correct its spelling.",
                    line.number,
                    path.display()
                ))
            }
        }
    }
    if let Some(flag) = &flags.bind {
        bind = flag.clone();
    }
    if let Some(flag) = &flags.socket {
        socket = flag.clone();
    }
    let bind: SocketAddr = bind.parse().map_err(|_| {
        format!("notebook: notebook.http.bind is `{bind}`, which is not an address and port such as `127.0.0.1:1070`.")
    })?;
    if !bind.ip().is_loopback() {
        return Err(format!(
            "notebook: notebook.http.bind is {bind}, which is not loopback; sign-in is not built yet, so the page door listens on loopback only."
        ));
    }
    for (name, dir) in &roots {
        check_root(name, dir)?;
    }
    Ok(Config {
        bind,
        socket,
        roots,
    })
}

/// Refuse a root that is not an existing directory.
pub fn check_root(name: &str, dir: &Path) -> Result<(), String> {
    if dir.is_dir() {
        Ok(())
    } else {
        Err(format!(
            "notebook: the root `{name}` is {}, which is not an existing directory; create it or remove its `notebook.root` line.",
            dir.display()
        ))
    }
}

/// The IRI prefix of one root's files.
pub fn root_prefix(root: &str) -> String {
    format!("urn:notebook:file:root:{root}:path:")
}

/// `urn:notebook:file:root:{root}:path:{path}` for one root, handing `{path}` to the file
/// endpoint as its `path` binding. An empty path names the root itself (its listing).
struct RootGrammar {
    prefix: String,
}

impl Grammar for RootGrammar {
    fn match_iri(&self, iri: &Iri) -> Option<Bindings> {
        let path = iri.as_str().strip_prefix(&self.prefix)?;
        let mut bindings = Bindings::new();
        bindings.insert("path", path);
        Some(bindings)
    }

    fn pattern(&self) -> String {
        format!("{}{{path}}", self.prefix)
    }
}

/// Each root's name and directory.
pub type RootList = Vec<(String, PathBuf)>;

/// The roots as one space whose set of jailed file endpoints is swapped while the host runs.
/// Reads are never cached (a file is a live fact), so a file changed on disk is read afresh.
#[derive(Default)]
pub struct Roots {
    mounted: RwLock<(RootList, Arc<EndpointSpace>)>,
}

impl Roots {
    /// A space with `roots` mounted.
    pub fn new(roots: &[(String, PathBuf)]) -> Roots {
        let space = Roots::default();
        space.mount(roots);
        space
    }

    /// Replace the mounted set with `roots`.
    pub fn mount(&self, roots: &[(String, PathBuf)]) {
        let mut space = EndpointSpace::new();
        for (name, dir) in roots {
            space = space.bind(
                RootGrammar {
                    prefix: root_prefix(name),
                },
                ikigai_fs::FileEndpoint::new(dir.clone()),
            );
        }
        *self.mounted.write().expect("roots lock") = (roots.to_vec(), Arc::new(space));
    }

    /// The names and directories mounted now.
    pub fn mounted(&self) -> Vec<(String, PathBuf)> {
        self.mounted.read().expect("roots lock").0.clone()
    }
}

impl Space for Roots {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        let space = self.mounted.read().expect("roots lock").1.clone();
        space.resolve(request, scope)
    }

    fn id(&self) -> Option<Iri> {
        Iri::parse("urn:iki:space:notebook:root").ok()
    }
}

/// The page door's view: the same roots, and nothing but `Source` resolves through it. A
/// `Sink`, `Delete` or any other verb finds no endpoint at all.
pub struct SourceOnly(pub Arc<dyn Space>);

impl Space for SourceOnly {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        if request.verb == Verb::Source {
            self.0.resolve(request, scope)
        } else {
            Resolution::Miss
        }
    }

    fn id(&self) -> Option<Iri> {
        Iri::parse("urn:iki:space:notebook:page-door").ok()
    }
}

/// The capability every page-door request runs under: read the roots, as the anonymous
/// principal, and nothing else.
pub fn anonymous_capability() -> Capability {
    Capability::scoped(["urn:cap:fs:read:."])
        .with_principal(ANONYMOUS_PRINCIPAL)
        .expect("the anonymous principal is an absolute IRI")
}

/// The page door's routes: `/file/root/{root}/path/{path}` reads one file.
pub fn page_routes() -> ikigai_web::RouteTable {
    ikigai_web::RouteTable::new(vec![ikigai_web::Route {
        redirect: None,
        pattern: "/file/root/{root}/path/{+path}".into(),
        iri_template: "urn:notebook:file:root:{root}:path:{+path}".into(),
        cap: None,
        cors: None,
        csp: None,
    }])
}

/// The roots whose lines changed between two readings, for the banner.
pub fn root_changes(
    before: &[(String, PathBuf)],
    after: &[(String, PathBuf)],
) -> (Vec<String>, Vec<String>) {
    let old: BTreeMap<_, _> = before.iter().cloned().collect();
    let new: BTreeMap<_, _> = after.iter().cloned().collect();
    let added = new
        .iter()
        .filter(|(k, v)| old.get(*k) != Some(v))
        .map(|(k, _)| k.clone())
        .collect();
    let removed = old
        .iter()
        .filter(|(k, v)| new.get(*k) != Some(v))
        .map(|(k, _)| k.clone())
        .collect();
    (added, removed)
}
