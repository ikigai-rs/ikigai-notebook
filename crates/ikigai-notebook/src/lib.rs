//! `ikigai-notebook`: a host for linked notes over a knowledge graph.
//!
//! The host is thin. It reads flat `notebook.` keys from the config home, mounts one jailed
//! `ikigai-fs` endpoint per configured root at `urn:notebook:file:root:{root}:path:{path}`
//! (the only names it answers for itself), mounts the modules its lock holds, and binds two
//! doors: the owner's `0600` Unix socket (`ikigai-ipc`) and a read-only loopback page door
//! (`ikigai-web`) whose two pages are composed with `ikigai-ui`'s page shell.
//!
//! In this release the roots are read-only on BOTH doors: no write is built yet.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use ikigai_core::{
    ArgRef, AsyncFnEndpoint, Bindings, Capability, Endpoint, EndpointSpace, Error, Fallback,
    FnEndpoint, Grammar, Invocation, InvokeFuture, Iri, Kernel, ReprType, Representation, Request,
    Resolution, Scope, Space, Verb,
};

pub mod mounts;

/// The prefix every key this host reads carries in the shared `config.toml`.
pub const KEY_PREFIX: &str = "notebook.";

/// The page door's address when the configuration names none.
pub const DEFAULT_BIND: &str = "127.0.0.1:1070";

/// The one named capability every page-door request runs under.
pub const ANONYMOUS_PRINCIPAL: &str = "urn:notebook:principal:anonymous";

/// What a write to a root answers, on either door, in this release.
pub const READ_ONLY_SENTENCE: &str =
    "notebook: the roots are read-only; writing and deleting files is not built yet.";

/// The usage `--help` prints.
pub const USAGE: &str =
    "usage: ikigai-notebook [serve] [--config PATH] [--bind ADDR] [--socket PATH]\n\
\n\
  serve           start the host (the default command)\n\
  --config PATH   read this config file instead of config.toml in the config home\n\
  --bind ADDR     the page door's loopback address, such as 127.0.0.1:1070\n\
  --socket PATH   where the owner's socket is bound\n\
  --help          print this usage";

/// The deepest file path the page door's routes reach, in segments under a root.
pub const PATH_DEPTH: usize = 16;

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

/// What the command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Serve, with these flags.
    Serve(Flags),
    /// Print [`USAGE`] and exit 0.
    Help,
}

/// Parse the arguments after the program name. `serve` is the default command.
pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Command, String> {
    let mut flags = Flags::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .ok_or_else(|| format!("notebook: the flag `{name}` needs a value after it."))
        };
        match arg.as_str() {
            "serve" => {}
            "--help" | "-h" | "help" => return Ok(Command::Help),
            "--config" => flags.config = Some(PathBuf::from(value("--config")?)),
            "--bind" => flags.bind = Some(value("--bind")?),
            "--socket" => flags.socket = Some(PathBuf::from(value("--socket")?)),
            other => {
                return Err(format!(
                    "notebook: `{other}` is not a command or flag; use `serve`, `--config PATH`, `--bind ADDR`, `--socket PATH` or `--help`."
                ))
            }
        }
    }
    Ok(Command::Serve(flags))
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

/// The `notebook.` lines of `text`, each value read by TOML's own rules (as gonk reads its
/// `gonk.` keys: the value of a one-key TOML document), so a trailing comment is accepted.
/// Other prefixes belong to other hosts sharing the config home and are skipped; a
/// `[notebook]` table is refused, since this host reads only flat keys.
fn notebook_lines(text: &str, path: &Path) -> Result<Vec<Line>, String> {
    let mut lines = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let number = index + 1;
        let line = raw.trim();
        if line.starts_with('[') {
            let header = line.trim_start_matches('[').trim_start();
            if header == "notebook"
                || header.starts_with("notebook.")
                || header.starts_with("notebook]")
            {
                return Err(format!(
                    "notebook: line {number} of {} opens a `[notebook]` table; write each setting as a flat `notebook.` key instead.",
                    path.display()
                ));
            }
            continue;
        }
        if !line.starts_with(KEY_PREFIX) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!(
                "notebook: line {number} of {} has no `=`; write it as `key = \"value\"`.",
                path.display()
            ));
        };
        let value = match format!("v = {value}").parse::<toml::Table>() {
            Ok(mut table) => match table.remove("v") {
                Some(toml::Value::String(text)) => text,
                _ => return Err(not_a_string(number, path)),
            },
            Err(_) => return Err(not_a_string(number, path)),
        };
        lines.push(Line {
            key: key.trim().to_string(),
            value,
            number,
        });
    }
    Ok(lines)
}

fn not_a_string(number: usize, path: &Path) -> String {
    format!(
        "notebook: line {number} of {} has a value that is not a quoted string; write it as `key = \"value\"`.",
        path.display()
    )
}

/// Expand a leading `~/` against the home directory.
fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

/// Whether `name` may name a root: letters, digits, `-` and `_`.
pub fn root_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Read the configuration at `path` and lay `flags` over it. Every refusal is one sentence.
///
/// `named` says whether `--config` named the file: a named file that does not exist refuses
/// the start, while the default `config.toml` being absent starts with the defaults.
pub fn load(path: &Path, flags: &Flags, named: bool) -> Result<Config, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !named => String::new(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "notebook: the config file {} named by `--config` does not exist; create it or name another.",
                path.display()
            ))
        }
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
                if !root_name_ok(name) {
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

/// The IRI of one file: `path` is decoded and spelled canonically (`ikigai-fs`'s encoding).
pub fn file_iri(root: &str, path: &str) -> String {
    format!("{}{}", root_prefix(root), ikigai_fs::encode_file_path(path))
}

/// Everything after a fixed prefix, as one binding: `{prefix}{var}`.
struct PrefixGrammar {
    prefix: String,
    var: &'static str,
}

impl Grammar for PrefixGrammar {
    fn match_iri(&self, iri: &Iri) -> Option<Bindings> {
        let rest = iri.as_str().strip_prefix(&self.prefix)?;
        let mut bindings = Bindings::new();
        bindings.insert(self.var, rest);
        Some(bindings)
    }

    fn pattern(&self) -> String {
        format!("{}{{{}}}", self.prefix, self.var)
    }
}

fn prefix(prefix: impl Into<String>, var: &'static str) -> PrefixGrammar {
    PrefixGrammar {
        prefix: prefix.into(),
        var,
    }
}

/// Each root's name and directory.
pub type RootList = Vec<(String, PathBuf)>;

/// The roots as one space whose set of jailed file endpoints is swapped while the host runs.
/// Reads are never cached (a file is a live fact), so a file changed on disk is read afresh.
///
/// This space is the raw `ikigai-fs` mounts: a host serves it only through [`ReadOnly`].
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
                prefix(root_prefix(name), "path"),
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

    fn entries(&self) -> Option<Vec<ikigai_core::SpaceEntry>> {
        self.mounted.read().expect("roots lock").1.entries()
    }

    fn id(&self) -> Option<Iri> {
        Iri::parse("urn:iki:space:notebook:root").ok()
    }
}

/// A space whose writes are refused: a `Sink` or `Delete` that would reach an endpoint in it
/// answers [`READ_ONLY_SENTENCE`] instead, whatever the caller's authority. Both doors serve
/// the roots through it.
pub struct ReadOnly(pub Arc<dyn Space>);

impl Space for ReadOnly {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        let found = self.0.resolve(request, scope);
        if matches!(request.verb, Verb::Sink | Verb::Delete) {
            found.map_endpoint(|_| {
                Arc::new(FnEndpoint::new("notebook-read-only", |_| {
                    Err(Error::Refused(READ_ONLY_SENTENCE.to_string()))
                }))
            })
        } else {
            found
        }
    }

    fn entries(&self) -> Option<Vec<ikigai_core::SpaceEntry>> {
        self.0.entries()
    }

    fn id(&self) -> Option<Iri> {
        self.0.id()
    }
}

/// The page door's view: nothing but `Source` resolves through it. A `Sink`, `Delete` or any
/// other verb finds no endpoint at all.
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

// --- the pages -------------------------------------------------------------------------------

/// The page family's name and the host's namespace for its titles and fragments.
pub const FAMILY: &str = "notebook";
const BASE: &str = "urn:notebook:";
const HTML: &str = "text/html; charset=utf-8";
const TEXT: &str = "text/plain; charset=utf-8";
const OCTET_STREAM: &str = "application/octet-stream";

/// The page door's routes: `/`, `/file/root/{root}/path/{path}` at every depth up to
/// [`PATH_DEPTH`], and `/ui/{file}` for the shell's own stylesheet and scripts.
pub fn page_routes() -> ikigai_web::RouteTable {
    let route = |pattern: String, iri_template: String| ikigai_web::Route {
        redirect: None,
        pattern,
        iri_template,
        cap: None,
        cors: None,
        csp: None,
    };
    let mut routes = vec![
        route("/".into(), format!("{BASE}page:home")),
        route("/ui/{file}".into(), "urn:iki:ui:{file}".into()),
    ];
    // A route variable captures ONE segment, so a nested path takes one route per depth,
    // its captures rejoined with `/` (gonk's browse routes do the same).
    for depth in 1..=PATH_DEPTH {
        let captures = (1..=depth)
            .map(|n| format!("{{+p{n}}}"))
            .collect::<Vec<_>>()
            .join("/");
        routes.push(route(
            format!("/file/root/{{root}}/path/{captures}"),
            format!("{BASE}page:file:root:{{root}}:path:{captures}"),
        ));
    }
    ikigai_web::RouteTable::new(routes)
}

/// The page door's edge: `ikigai-web`'s page preset (its CSP, no inline script or style),
/// the routes above as an exhaustive allow-list, and nothing else.
pub fn edge_config() -> ikigai_web::EdgeConfig {
    ikigai_web::EdgeConfig {
        routes: page_routes(),
        routes_only: true,
        security: Some(ikigai_web::SecurityHeaders::html_door()),
        ..Default::default()
    }
}

/// The URL of one file's page.
///
/// The door decodes each path segment before it fills a route, and an IRI cannot carry a
/// space or a `<`, so each segment carries the file's canonical IRI spelling
/// (`ikigai-fs`'s encoding) encoded once more: `my note.md` is `my%2520note.md`. A plain name
/// (`garden.md`, `sub/n.md`) is the same either way.
pub fn file_href(root: &str, path: &str) -> String {
    let encoded = ikigai_fs::encode_file_path(path);
    let segments: Vec<String> = encoded
        .split('/')
        .map(ikigai_fn::html::url_segment)
        .collect();
    format!(
        "/file/root/{}/path/{}",
        ikigai_fn::html::url_segment(root),
        segments.join("/")
    )
}

fn html(body: String) -> Representation {
    Representation::new(ReprType::new(HTML), body.into_bytes())
}

/// Split `{root}:path:{path}`; the path stays as it arrived.
fn split_file_name(rest: &str) -> Result<(&str, &str), Error> {
    let (root, path) = rest
        .split_once(":path:")
        .filter(|(root, _)| root_name_ok(root))
        .ok_or_else(|| Error::InvalidArgument {
            name: "name".into(),
            detail: format!("`{rest}` is not `{{root}}:path:{{path}}`"),
        })?;
    Ok((root, path))
}

/// `path` decoded once (it may arrive percent-encoded); a malformed escape is refused.
fn decoded(path: &str) -> Result<String, Error> {
    ikigai_fn::html::percent_decode(path, false).map_err(|e| Error::InvalidArgument {
        name: "path".into(),
        detail: e.to_string(),
    })
}

/// A file's bytes, read through the kernel under the caller's capability.
async fn read_file(inv: &Invocation<'_>, root: &str, path: &str) -> Result<Vec<u8>, Error> {
    let iri = Iri::parse(file_iri(root, path)).map_err(|e| Error::InvalidArgument {
        name: "path".into(),
        detail: e.to_string(),
    })?;
    let request =
        Request::new(Verb::Source, iri).with_arg("as", ArgRef::Inline(OCTET_STREAM.into()));
    Ok(inv.issue(request).await?.bytes.to_vec())
}

/// Every file under `dir` of `root`, depth first, sorted, as paths relative to the root.
/// Read through the kernel: a directory is what answers a `text/uri-list` read.
fn list_files<'a>(
    inv: &'a Invocation<'a>,
    root: &'a str,
    dir: String,
    depth: usize,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Vec<String>> + Send + 'a>> {
    Box::pin(async move {
        let Ok(listing) = read_file(inv, root, &dir).await else {
            return Vec::new();
        };
        let mut files = Vec::new();
        for name in String::from_utf8_lossy(&listing).lines() {
            if name.is_empty() {
                continue;
            }
            let path = if dir.is_empty() {
                name.to_string()
            } else {
                format!("{dir}/{name}")
            };
            let Ok(iri) = Iri::parse(file_iri(root, &path)) else {
                continue;
            };
            let probe = Request::new(Verb::Source, iri)
                .with_arg("as", ArgRef::Inline(b"text/uri-list".to_vec()));
            if inv.issue(probe).await.is_ok() {
                if depth < PATH_DEPTH {
                    files.extend(list_files(inv, root, path, depth + 1).await);
                }
            } else {
                files.push(path);
            }
        }
        files
    })
}

/// The home page's fragment: each root by name, and under it every file it holds, each a link.
fn home_fragment(roots: Arc<Roots>) -> AsyncFnEndpoint {
    AsyncFnEndpoint::new(
        "notebook-fragment-home",
        move |inv: &Invocation<'_>| -> InvokeFuture<'_> {
            let roots = roots.mounted();
            Box::pin(async move {
                let mut out = String::from("<h1>Notebook</h1>\n");
                if roots.is_empty() {
                    out.push_str("<p>No root is configured. Add a <code>notebook.root</code> line to the config file.</p>\n");
                }
                for (name, _) in &roots {
                    let files = list_files(inv, name, String::new(), 1).await;
                    out.push_str(&format!(
                        "<section aria-labelledby=\"root-{id}\">\n<h2 id=\"root-{id}\">{text}</h2>\n",
                        id = ikigai_fn::html::attr(name),
                        text = ikigai_fn::html::html_text(name),
                    ));
                    if files.is_empty() {
                        out.push_str("<p>This root holds no files.</p>\n");
                    } else {
                        out.push_str("<ul>\n");
                        for file in &files {
                            out.push_str(&format!(
                                "<li><a href=\"{}\">{}</a></li>\n",
                                ikigai_fn::html::attr(&file_href(name, file)),
                                ikigai_fn::html::html_text(file)
                            ));
                        }
                        out.push_str("</ul>\n");
                    }
                    out.push_str("</section>\n");
                }
                Ok(html(out))
            })
        },
    )
}

/// One file's fragment: a `.md` file rendered by `ikigai-fn`'s safe Markdown renderer, any
/// other file shown as escaped text. A file is never answered under its own media type.
fn file_fragment() -> AsyncFnEndpoint {
    AsyncFnEndpoint::new(
        "notebook-fragment-file",
        |inv: &Invocation<'_>| -> InvokeFuture<'_> {
            Box::pin(async move {
                let rest = inv.bindings.get("name").unwrap_or_default().to_string();
                let (root, path) = split_file_name(&rest)?;
                let path = decoded(path)?;
                let bytes = read_file(inv, root, &path).await?;
                let text = String::from_utf8_lossy(&bytes);
                let body = if path.ends_with(".md") {
                    ikigai_fn::markdown::render_untrusted(
                        &text,
                        &ikigai_fn::markdown::Options { heading_offset: 1 },
                    )
                } else {
                    format!("<pre>{}</pre>", ikigai_fn::html::html_text(&text))
                };
                Ok(html(format!(
                    "<nav aria-label=\"Breadcrumb\"><a href=\"/\">All files</a></nav>\n<h1>{}</h1>\n<p>In the root {}.</p>\n<article>\n{body}\n</article>",
                    ikigai_fn::html::html_text(&path),
                    ikigai_fn::html::html_text(root),
                )))
            })
        },
    )
}

/// One file's title: its path, as text (the shell escapes it).
fn file_title() -> AsyncFnEndpoint {
    AsyncFnEndpoint::new(
        "notebook-title-file",
        |inv: &Invocation<'_>| -> InvokeFuture<'_> {
            Box::pin(async move {
                let rest = inv.bindings.get("name").unwrap_or_default().to_string();
                let (root, path) = split_file_name(&rest)?;
                let path = decoded(path)?;
                Ok(Representation::new(
                    ReprType::new(TEXT),
                    format!("{path} in {root} - Notebook").into_bytes(),
                ))
            })
        },
    )
}

/// `{base}page:file:root:{root}:path:{path}`: the shell over one file.
///
/// `ikigai-ui`'s [`Pages`](ikigai_ui::Pages) bounds a page name to `A-Z a-z 0-9 : . _ ~ -`, and a
/// file path holds `/` and `%`, so this page fills the same shell the same way the library's
/// own pages do (`compose_over` the shell with `family`, `name` and `theme` set by the host),
/// with the path in its canonical percent-encoded spelling.
fn file_page() -> AsyncFnEndpoint {
    let composer = Arc::new(
        ikigai_fn::compose_over(Iri::parse(ikigai_ui::SHELL).expect("an IRI"))
            .named("notebook-page-file"),
    );
    AsyncFnEndpoint::new(
        "notebook-page-file",
        move |inv: &Invocation<'_>| -> InvokeFuture<'_> {
            let composer = composer.clone();
            Box::pin(async move {
                let rest = inv.bindings.get("name").unwrap_or_default().to_string();
                let (root, path) = split_file_name(&rest)?;
                let path = ikigai_fs::encode_file_path(&decoded(path)?);
                let theme = inv.optional_str("theme")?.unwrap_or("auto");
                if !ikigai_ui::THEMES.contains(&theme) {
                    return Err(Error::InvalidArgument {
                        name: "theme".into(),
                        detail: format!("choose one of {}", ikigai_ui::THEMES.join(", ")),
                    });
                }
                let name = format!("file:root:{root}:path:{path}");
                let mut vars = Bindings::new();
                vars.insert("family", FAMILY);
                vars.insert("name", name.as_str());
                vars.insert("theme", theme);
                composer.invoke(&inv.with_bindings(&vars)).await
            })
        },
    )
}

/// The pages' names: the shell family (`ikigai-ui`'s [`Pages`](ikigai_ui::Pages)) and the
/// host's header, titles and fragments. The shell's own artifacts are `ikigai_ui::space()`,
/// mounted beside it.
pub fn pages_space(roots: Arc<Roots>) -> Arc<dyn Space> {
    let fixed = |id: &'static str, media: &'static str, body: &'static str| {
        FnEndpoint::new(id, move |_| {
            Ok(Representation::new(ReprType::new(media), body.as_bytes().to_vec()).cacheable())
        })
    };
    let own = EndpointSpace::new()
        .bind(
            ikigai_core::Exact::new(format!("{BASE}header")),
            fixed(
                "notebook-header",
                HTML,
                "<nav aria-label=\"Site\"><a href=\"/\">Notebook</a></nav>",
            ),
        )
        .bind(
            ikigai_core::Exact::new(format!("{BASE}title:home")),
            fixed("notebook-title-home", TEXT, "Notebook"),
        )
        .bind(
            ikigai_core::Exact::new(format!("{BASE}fragment:home")),
            home_fragment(roots),
        )
        .bind(
            prefix(format!("{BASE}title:file:root:"), "name"),
            file_title(),
        )
        .bind(
            prefix(format!("{BASE}fragment:file:root:"), "name"),
            file_fragment(),
        )
        .bind(
            prefix(format!("{BASE}page:file:root:"), "name"),
            file_page(),
        );
    let family = ikigai_ui::Pages::new(FAMILY, BASE)
        .stylesheet("/ui/base.css")
        .build()
        .expect("the notebook page family is well formed");
    Arc::new(Fallback::new(vec![Arc::new(own), Arc::new(family)]))
}

/// The kernel the page door serves: the roots (read-only) and the pages, through
/// [`SourceOnly`], and nothing else.
pub fn page_kernel(roots: Arc<Roots>) -> Kernel {
    let space = Fallback::new(vec![
        Arc::new(ReadOnly(roots.clone())) as Arc<dyn Space>,
        pages_space(roots),
        Arc::new(ikigai_ui::space()),
    ]);
    Kernel::with_meta_renderer(
        Arc::new(SourceOnly(Arc::new(space))),
        Arc::new(ikigai_vocab::TurtleRenderer),
    )
}

/// The host's kernel, which the owner's socket serves: the roots (read-only), the pages, and
/// every module in `modules`, in that order, with a Meta renderer so `urn:kernel:catalog`
/// answers.
pub fn host_kernel(roots: Arc<Roots>, modules: Vec<mounts::Mounted>) -> Kernel {
    let mut spaces: Vec<Arc<dyn Space>> =
        vec![Arc::new(ReadOnly(roots.clone())), pages_space(roots)];
    spaces.extend(modules.into_iter().map(|m| m.space));
    let hub =
        Fallback::new(spaces).named(Iri::parse("urn:iki:space:notebook:hub").expect("an IRI"));
    Kernel::with_meta_renderer(Arc::new(hub), Arc::new(ikigai_vocab::TurtleRenderer))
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

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::block_on;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nbu{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("note.md"), "kept\n").unwrap();
        dir
    }

    fn sink(kernel: &Kernel, cap: &Capability) -> ikigai_core::Result<Representation> {
        let request = Request::new(
            Verb::Sink,
            Iri::parse("urn:notebook:file:root:vault:path:note.md").unwrap(),
        )
        .with_arg("content", ArgRef::Inline(b"written".to_vec()));
        block_on(kernel.issue(request, cap))
    }

    #[test]
    fn the_page_door_capability_alone_refuses_a_sink() {
        let dir = scratch("cap");
        let roots = Arc::new(Roots::new(&[("vault".into(), dir.clone())]));
        // No SourceOnly, no ReadOnly: only the anonymous capability stands in the way.
        let kernel = Kernel::new(roots);
        assert!(sink(&kernel, &anonymous_capability()).is_err());
        assert_eq!(std::fs::read(dir.join("note.md")).unwrap(), b"kept\n");
        // The same Sink under root authority writes, so it is the capability that refused.
        assert!(sink(&kernel, &Capability::root()).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn source_only_alone_refuses_a_sink() {
        let dir = scratch("only");
        let roots = Arc::new(Roots::new(&[("vault".into(), dir.clone())]));
        let kernel = Kernel::new(Arc::new(SourceOnly(roots)));
        assert!(sink(&kernel, &Capability::root()).is_err());
        assert_eq!(std::fs::read(dir.join("note.md")).unwrap(), b"kept\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn read_only_alone_refuses_a_sink_with_its_sentence() {
        let dir = scratch("ro");
        let roots = Arc::new(Roots::new(&[("vault".into(), dir.clone())]));
        let kernel = Kernel::new(Arc::new(ReadOnly(roots)));
        let refused = sink(&kernel, &Capability::root()).unwrap_err();
        assert!(
            refused.to_string().contains(READ_ONLY_SENTENCE),
            "{refused}"
        );
        assert_eq!(std::fs::read(dir.join("note.md")).unwrap(), b"kept\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_value_may_carry_a_trailing_comment() {
        let lines = notebook_lines(
            "notebook.http.bind = \"127.0.0.1:9\" # the page door\n",
            Path::new("c.toml"),
        )
        .unwrap();
        assert_eq!(lines[0].value, "127.0.0.1:9");
    }

    #[test]
    fn help_is_a_command() {
        assert_eq!(parse_args(["--help".to_string()]), Ok(Command::Help));
    }
}
