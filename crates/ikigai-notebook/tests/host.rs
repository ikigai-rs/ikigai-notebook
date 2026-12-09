//! Hermetic tests of the host binary: a scratch config home, the sample vault copied into a
//! scratch directory, the page door on port 0 (its port read from the banner), and the socket
//! at a short path under the system temp directory.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use ikigai_core::{Iri, Request, Verb};
use ikigai_resolve::Resolver;

const BIN: &str = env!("CARGO_BIN_EXE_ikigai-notebook");

/// What a browser sends when it navigates to a page.
const BROWSER_ACCEPT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A short `0700` scratch directory under the system temp directory (a Unix socket path must
/// stay under 104 bytes).
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("nb{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let dir = dir.canonicalize().unwrap();
        Scratch(dir)
    }
    fn vault(&self) -> PathBuf {
        let vault = self.0.join("vault");
        if !vault.exists() {
            std::fs::create_dir_all(&vault).unwrap();
            let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sample/vault");
            for entry in std::fs::read_dir(sample).unwrap() {
                let entry = entry.unwrap();
                std::fs::copy(entry.path(), vault.join(entry.file_name())).unwrap();
            }
        }
        vault
    }
    fn config(&self) -> PathBuf {
        self.0.join("config.toml")
    }
    fn socket(&self) -> PathBuf {
        self.0.join("nb.sock")
    }
    /// The binary, with its config and data homes inside the scratch directory (the store
    /// opens under the data home), so no test reads or writes the machine's own.
    fn command(&self) -> Command {
        let mut command = Command::new(BIN);
        command
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_DATA_HOME", self.0.join("data"));
        command
    }
    fn write_config(&self, lines: &str) {
        let text = format!(
            "notebook.http.bind = \"127.0.0.1:0\"\nnotebook.socket = \"{}\"\n{lines}",
            self.socket().display()
        );
        std::fs::write(self.config(), text).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Host {
    child: Child,
    lines: Receiver<String>,
    banner: Vec<String>,
    page: SocketAddr,
}

impl Host {
    fn start(scratch: &Scratch) -> Host {
        let mut child = scratch
            .command()
            .args(["serve", "--config"])
            .arg(scratch.config())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if tx.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        // The host is owned (and so killed on drop) before anything here can panic.
        let mut host = Host {
            child,
            lines,
            banner: Vec::new(),
            page: SocketAddr::from(([0, 0, 0, 0], 0)),
        };
        loop {
            let line = host
                .lines
                .recv_timeout(Duration::from_secs(30))
                .expect("the host prints its banner");
            host.banner.push(line.clone());
            if let Some(addr) = line.strip_prefix("notebook: page door at http://") {
                host.page = addr.trim_end_matches('/').parse().unwrap();
                return host;
            }
        }
    }

    fn wait_for(&self, wanted: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(line) = self.lines.recv_timeout(Duration::from_millis(200)) {
                if line == wanted {
                    return;
                }
            }
        }
        panic!("the host never printed `{wanted}`");
    }

    fn http(&self, method: &str, path: &str) -> (u16, String) {
        let (status, _, body) = self.request(method, path, None);
        (status, body)
    }

    /// A GET as a browser sends it, answering the status, the headers and the body.
    fn browse(&self, path: &str) -> (u16, String, String) {
        self.request("GET", path, Some(BROWSER_ACCEPT))
    }

    fn request(&self, method: &str, path: &str, accept: Option<&str>) -> (u16, String, String) {
        let mut stream = TcpStream::connect(self.page).unwrap();
        let accept = accept
            .map(|a| format!("Accept: {a}\r\n"))
            .unwrap_or_default();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {}\r\n{accept}Content-Length: 0\r\nConnection: close\r\n\r\n",
            self.page
        )
        .unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).unwrap();
        let answer = String::from_utf8_lossy(&answer).to_string();
        let status = answer[9..12].parse().unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap_or((&answer, ""));
        (status, head.to_string(), body.to_string())
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Run the host to its refusal and answer what it printed on stderr. A host that wrongly
/// starts is killed after 30 seconds and fails the test, so it cannot hang it.
fn refusal(scratch: &Scratch) -> String {
    let mut command = scratch.command();
    command.arg("--config").arg(scratch.config());
    run_to_exit(command, false)
}

/// Run `command` to its exit, within 30 seconds, and answer its stderr (or its stdout when
/// `success` is wanted). The exit must be a failure, or a success when `success`.
fn run_to_exit(mut command: Command, success: bool) -> String {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the host started instead of refusing");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status.success(), success, "exit status {status}");
    let mut out = String::new();
    if success {
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
    } else {
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
    }
    out.trim_end().to_string()
}

fn source(socket: &Path, iri: &str) -> ikigai_core::Result<Vec<u8>> {
    let resolver = ikigai_ipc::connect(socket).unwrap();
    resolver
        .issue(Request::new(Verb::Source, Iri::parse(iri).unwrap()))
        .map(|(repr, _)| repr.bytes)
}

fn with_vault(scratch: &Scratch) -> PathBuf {
    let vault = scratch.vault();
    scratch.write_config(&format!("notebook.root = \"vault={}\"\n", vault.display()));
    vault
}

#[test]
fn starts_on_the_sample_vault_and_names_its_doors() {
    let scratch = Scratch::new();
    let vault = with_vault(&scratch);
    let host = Host::start(&scratch);
    assert_eq!(
        host.banner,
        vec![
            format!("notebook: root vault at {}", vault.display()),
            format!("notebook: socket at {}", scratch.socket().display()),
            format!("notebook: page door at http://{}/", host.page),
        ]
    );
}

#[test]
fn the_page_door_listens_on_loopback() {
    let scratch = Scratch::new();
    with_vault(&scratch);
    let host = Host::start(&scratch);
    assert!(host.page.ip().is_loopback(), "bound {}", host.page);
    assert_eq!(host.page.ip().to_string(), "127.0.0.1");
}

#[test]
fn an_unknown_key_refuses_naming_it_and_its_line() {
    let scratch = Scratch::new();
    with_vault(&scratch);
    let mut text = std::fs::read_to_string(scratch.config()).unwrap();
    text.push_str("notebook.color = \"blue\"\n");
    std::fs::write(scratch.config(), text).unwrap();
    assert_eq!(
        refusal(&scratch),
        format!(
            "notebook: line 4 of {} sets the unknown key `notebook.color`; remove it or correct its spelling.",
            scratch.config().display()
        )
    );
}

#[test]
fn a_missing_root_refuses_naming_it() {
    let scratch = Scratch::new();
    let gone = scratch.0.join("gone");
    scratch.write_config(&format!("notebook.root = \"lost={}\"\n", gone.display()));
    assert_eq!(
        refusal(&scratch),
        format!(
            "notebook: the root `lost` is {}, which is not an existing directory; create it or remove its `notebook.root` line.",
            gone.display()
        )
    );
}

#[test]
fn a_bind_that_is_not_loopback_refuses() {
    let scratch = Scratch::new();
    let vault = scratch.vault();
    std::fs::write(
        scratch.config(),
        format!(
            "notebook.http.bind = \"0.0.0.0:1070\"\nnotebook.socket = \"{}\"\nnotebook.root = \"vault={}\"\n",
            scratch.socket().display(),
            vault.display()
        ),
    )
    .unwrap();
    assert_eq!(
        refusal(&scratch),
        "notebook: notebook.http.bind is 0.0.0.0:1070, which is not loopback; sign-in is not built yet, so the page door listens on loopback only."
    );
}

#[test]
fn the_socket_sources_a_root_file() {
    let scratch = Scratch::new();
    let vault = with_vault(&scratch);
    let _host = Host::start(&scratch);
    let bytes = source(
        &scratch.socket(),
        "urn:notebook:file:root:vault:path:garden.md",
    )
    .unwrap();
    assert_eq!(bytes, std::fs::read(vault.join("garden.md")).unwrap());
}

#[test]
fn the_page_door_shows_a_file_and_its_new_text_after_a_change() {
    let scratch = Scratch::new();
    let vault = with_vault(&scratch);
    let host = Host::start(&scratch);
    let (status, head, body) = host.browse("/file/root/vault/path/index.md");
    assert_eq!(status, 200, "{body}");
    assert!(head.contains("Content-Type: text/html"), "{head}");
    assert!(
        body.contains("<html lang=\"en\" data-theme=\"auto\">"),
        "{body}"
    );
    assert!(
        body.contains("<link rel=\"stylesheet\" href=\"/ui/tokens.css\">"),
        "{body}"
    );
    assert!(
        body.contains("<title>index.md in vault - Notebook</title>"),
        "{body}"
    );
    // The Markdown is rendered by ikigai-fn: the file's `# Index` is a heading.
    assert!(body.contains("<h2>Index</h2>"), "{body}");

    std::fs::write(vault.join("index.md"), "# Index\n\nChanged on disk.\n").unwrap();
    let (status, _, body) = host.browse("/file/root/vault/path/index.md");
    assert_eq!(status, 200);
    assert!(body.contains("<p>Changed on disk.</p>"), "{body}");
}

#[test]
fn every_page_carries_the_html_door_csp_and_takes_each_theme() {
    let scratch = Scratch::new();
    with_vault(&scratch);
    let host = Host::start(&scratch);
    for theme in ["auto", "light", "dark", "high-contrast"] {
        for path in ["/", "/file/root/vault/path/garden.md"] {
            let (status, head, body) = host.browse(&format!("{path}?theme={theme}"));
            assert_eq!(status, 200, "{path} {theme}: {body}");
            assert!(
                head.contains("Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self'"),
                "{head}"
            );
            assert!(body.contains(&format!("data-theme=\"{theme}\"")), "{body}");
            for structure in [
                "<html lang=\"en\"",
                "<a class=\"ui-skip\" href=\"#main\">Skip to content</a>",
                "<div id=\"status\" role=\"status\" aria-live=\"polite\"></div>",
                "<main id=\"main\" tabindex=\"-1\">",
                "<nav aria-label=\"Site\">",
            ] {
                assert!(
                    body.contains(structure),
                    "{path} {theme}: {structure}\n{body}"
                );
            }
        }
    }
    for asset in ["/ui/tokens.css", "/ui/shell.js", "/ui/htmx", "/ui/base.css"] {
        let (status, _, _) = host.browse(asset);
        assert_eq!(status, 200, "{asset}");
    }
}

#[test]
fn the_home_page_lists_every_file_as_a_link() {
    let scratch = Scratch::new();
    let vault = with_vault(&scratch);
    std::fs::create_dir_all(vault.join("sub")).unwrap();
    std::fs::write(vault.join("sub/n.md"), "nested\n").unwrap();
    let host = Host::start(&scratch);
    let (status, _, body) = host.browse("/");
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("<h2 id=\"root-vault\">vault</h2>"), "{body}");
    let mut files: Vec<String> = std::fs::read_dir(&vault)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "sub")
        .collect();
    files.push("sub/n.md".into());
    for file in files {
        assert!(
            body.contains(&format!(
                "<li><a href=\"/file/root/vault/path/{file}\">{file}</a></li>"
            )),
            "{file} is not listed: {body}"
        );
    }
}

#[test]
fn a_nested_file_is_served_at_its_plain_path() {
    let scratch = Scratch::new();
    let vault = with_vault(&scratch);
    std::fs::create_dir_all(vault.join("sub/deeper")).unwrap();
    std::fs::write(vault.join("sub/deeper/n.md"), "Nested *note*.\n").unwrap();
    let host = Host::start(&scratch);
    let (status, _, body) = host.browse("/file/root/vault/path/sub/deeper/n.md");
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("<p>Nested <em>note</em>.</p>"), "{body}");
}

#[test]
fn markup_in_a_file_or_its_name_arrives_escaped() {
    let scratch = Scratch::new();
    let vault = with_vault(&scratch);
    std::fs::write(vault.join("evil.html"), "<script>alert(1)</script>\n").unwrap();
    std::fs::write(vault.join("evil.js"), "alert(1)\n").unwrap();
    std::fs::write(vault.join("evil.md"), "<script>alert(1)</script>\n").unwrap();
    std::fs::write(vault.join("<em>bold.md"), "named\n").unwrap();
    let host = Host::start(&scratch);
    for file in ["evil.html", "evil.md"] {
        let (status, head, body) = host.browse(&format!("/file/root/vault/path/{file}"));
        assert_eq!(status, 200, "{file}: {body}");
        assert!(head.contains("Content-Type: text/html"), "{head}");
        assert!(!body.contains("<script>alert(1)"), "{file}: {body}");
        assert!(
            body.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
            "{file}: {body}"
        );
    }
    // A script file is a page that shows its text, never a script.
    let (status, head, body) = host.browse("/file/root/vault/path/evil.js");
    assert_eq!(status, 200, "{body}");
    assert!(head.contains("Content-Type: text/html"), "{head}");
    assert!(body.contains("<pre>alert(1)\n</pre>"), "{body}");

    let (status, _, body) = host.browse("/");
    assert_eq!(status, 200);
    assert!(!body.contains("<em>bold"), "{body}");
    assert!(
        body.contains(
            "<li><a href=\"/file/root/vault/path/%253Cem%253Ebold.md\">&lt;em&gt;bold.md</a></li>"
        ),
        "{body}"
    );
    let (status, _, body) = host.browse("/file/root/vault/path/%253Cem%253Ebold.md");
    assert_eq!(status, 200, "{body}");
    assert!(!body.contains("<em>bold"), "{body}");
    assert!(body.contains("<h1>&lt;em&gt;bold.md</h1>"), "{body}");
}

#[test]
fn the_edge_serves_only_its_routes() {
    let scratch = Scratch::new();
    with_vault(&scratch);
    let host = Host::start(&scratch);
    for path in [
        "/kernel/actions",
        "/notebook/file/root/vault/path/index.md",
        "/kernel/catalog",
    ] {
        let (status, _, _) = host.browse(path);
        assert_eq!(status, 404, "{path}");
    }
}

#[test]
fn the_page_door_refuses_every_verb_but_source() {
    let scratch = Scratch::new();
    let vault = with_vault(&scratch);
    let before = std::fs::read(vault.join("index.md")).unwrap();
    let host = Host::start(&scratch);
    for method in ["PUT", "POST", "DELETE", "PATCH"] {
        let (status, _) = host.http(method, "/file/root/vault/path/index.md");
        assert!(status >= 400, "{method} answered {status}");
    }
    assert!(vault.join("index.md").exists());
    assert_eq!(std::fs::read(vault.join("index.md")).unwrap(), before);
}

#[test]
fn path_escapes_are_refused_on_the_socket() {
    let scratch = Scratch::new();
    let vault = with_vault(&scratch);
    std::fs::write(scratch.0.join("secret.txt"), "outside").unwrap();
    std::os::unix::fs::symlink(scratch.0.join("secret.txt"), vault.join("out.md")).unwrap();
    let _host = Host::start(&scratch);
    let outside = scratch.0.join("secret.txt");
    for path in ["../secret.txt", outside.to_str().unwrap(), "out.md"] {
        let iri = format!("urn:notebook:file:root:vault:path:{path}");
        assert!(
            source(&scratch.socket(), &iri).is_err(),
            "{path} was served"
        );
    }
}

#[test]
fn path_escapes_are_refused_on_the_page() {
    let scratch = Scratch::new();
    let vault = with_vault(&scratch);
    std::fs::write(scratch.0.join("secret.txt"), "outside").unwrap();
    std::os::unix::fs::symlink(scratch.0.join("secret.txt"), vault.join("out.md")).unwrap();
    let host = Host::start(&scratch);
    let outside = format!("{}", scratch.0.join("secret.txt").display()).replace('/', "%2F");
    for path in [
        "..%2Fsecret.txt",
        "%2E%2E%2Fsecret.txt",
        outside.as_str(),
        "out.md",
    ] {
        let (status, body) = host.http("GET", &format!("/file/root/vault/path/{path}"));
        assert!(status >= 400, "{path} answered {status}");
        assert!(!body.contains("outside"), "{path} leaked the file");
    }
}

#[test]
fn a_root_line_added_is_mounted_and_one_removed_is_unmounted() {
    let scratch = Scratch::new();
    let vault = with_vault(&scratch);
    let host = Host::start(&scratch);
    let extra = scratch.0.join("extra");
    std::fs::create_dir_all(&extra).unwrap();
    std::fs::write(extra.join("note.md"), "extra note\n").unwrap();
    let iri = "urn:notebook:file:root:extra:path:note.md";
    assert!(source(&scratch.socket(), iri).is_err());

    // A different length, so the change is seen even within the file system's mtime grain.
    scratch.write_config(&format!(
        "notebook.root = \"vault={}\"\nnotebook.root = \"extra={}\"\n",
        vault.display(),
        extra.display()
    ));
    host.wait_for("notebook: root extra mounted");
    assert_eq!(source(&scratch.socket(), iri).unwrap(), b"extra note\n");

    scratch.write_config(&format!("notebook.root = \"vault={}\"\n", vault.display()));
    host.wait_for("notebook: root extra unmounted");
    assert!(source(&scratch.socket(), iri).is_err());
}

fn issue(socket: &Path, request: Request) -> ikigai_core::Result<Vec<u8>> {
    let resolver = ikigai_ipc::connect(socket).unwrap();
    resolver.issue(request).map(|(repr, _)| repr.bytes.to_vec())
}

#[test]
fn the_socket_refuses_to_write_or_delete_a_root_file() {
    let scratch = Scratch::new();
    let vault = with_vault(&scratch);
    let before: Vec<_> = {
        let mut names: Vec<_> = std::fs::read_dir(&vault)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let journal = std::fs::read(vault.join("journal.md")).unwrap();
    let _host = Host::start(&scratch);
    for (verb, path) in [
        (Verb::Sink, "written.md"),
        (Verb::Sink, "journal.md"),
        (Verb::Delete, "journal.md"),
        (Verb::Delete, "garden.md"),
    ] {
        let iri = Iri::parse(format!("urn:notebook:file:root:vault:path:{path}")).unwrap();
        let request = Request::new(verb, iri).with_arg(
            "content",
            ikigai_core::ArgRef::Inline(b"overwritten".to_vec()),
        );
        let refused = issue(&scratch.socket(), request).unwrap_err();
        assert!(
            refused.to_string().contains(
                "notebook: the roots are read-only; writing and deleting files is not built yet."
            ),
            "{verb:?} {path}: {refused}"
        );
    }
    let mut after: Vec<_> = std::fs::read_dir(&vault)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    after.sort();
    assert_eq!(after, before, "a file was added or removed");
    assert_eq!(std::fs::read(vault.join("journal.md")).unwrap(), journal);
}

#[test]
fn the_catalog_holds_a_name_from_every_mounted_module() {
    let scratch = Scratch::new();
    with_vault(&scratch);
    let _host = Host::start(&scratch);
    let catalog = issue(
        &scratch.socket(),
        Request::new(Verb::Source, Iri::parse("urn:kernel:catalog").unwrap()),
    )
    .expect("the catalog answers");
    let catalog = String::from_utf8_lossy(&catalog).to_string();
    // One endpoint each module binds, by its id, in the composition order of src/mounts.rs.
    for (module, id) in [
        ("ikigai-fs (the roots)", "file"),
        ("the pages", "notebook-page-file"),
        ("ikigai-store", "store-select"),
        ("ikigai-sparql", "sparql-select"),
        ("ikigai-shacl", "shacl-validate"),
        ("ikigai-reason", "reason-closure"),
        ("ikigai-jsonld", "jsonld-expand"),
        ("ikigai-rdf", "rdf-union"),
        ("ikigai-fn", "toUpper"),
        ("ikigai-html", "html-graph"),
        ("ikigai-markdown", "markdown-lift"),
        ("ikigai-org", "org-agenda"),
        ("ikigai-knowledge", "knowledge-graph"),
        ("ikigai-llm", "llm-ask"),
        ("ikigai-http", "http-get"),
        ("ikigai-secret", "secret-unlock"),
        ("ikigai-lisp", "eval"),
        ("ikigai-script", "script-run"),
        ("ikigai-log", "log-write"),
        ("ikigai-diagram", "diagram-kernel"),
        ("ikigai-time", "time-schedule"),
        ("ikigai-ui", "ui-template-shell"),
    ] {
        let name = format!("ik:id \"{id}\"");
        assert!(
            catalog.contains(&name),
            "{module}: `{name}` is not in the catalog"
        );
    }
}

#[test]
fn an_invalid_root_name_refuses() {
    let scratch = Scratch::new();
    let vault = scratch.vault();
    scratch.write_config(&format!(
        "notebook.root = \"my vault={}\"\n",
        vault.display()
    ));
    assert_eq!(
        refusal(&scratch),
        format!(
            "notebook: line 3 of {} names the root `my vault`; a root name uses only letters, digits, `-` and `_`.",
            scratch.config().display()
        )
    );
}

#[test]
fn a_named_config_file_that_does_not_exist_refuses() {
    let scratch = Scratch::new();
    assert_eq!(
        refusal(&scratch),
        format!(
            "notebook: the config file {} named by `--config` does not exist; create it or name another.",
            scratch.config().display()
        )
    );
}

#[test]
fn a_notebook_table_refuses() {
    let scratch = Scratch::new();
    with_vault(&scratch);
    let mut text = std::fs::read_to_string(scratch.config()).unwrap();
    text.push_str("[notebook]\nroot = \"x=/tmp\"\n");
    std::fs::write(scratch.config(), text).unwrap();
    assert_eq!(
        refusal(&scratch),
        format!(
            "notebook: line 4 of {} opens a `[notebook]` table; write each setting as a flat `notebook.` key instead.",
            scratch.config().display()
        )
    );
}

#[test]
fn a_trailing_comment_is_accepted() {
    let scratch = Scratch::new();
    let vault = scratch.vault();
    scratch.write_config(&format!(
        "notebook.root = \"vault={}\" # the sample vault\n",
        vault.display()
    ));
    let host = Host::start(&scratch);
    assert_eq!(
        host.banner[0],
        format!("notebook: root vault at {}", vault.display())
    );
}

#[test]
fn help_prints_usage_and_exits_zero() {
    let scratch = Scratch::new();
    let mut command = scratch.command();
    command.arg("--help");
    let usage = run_to_exit(command, true);
    assert!(
        usage.starts_with("usage: ikigai-notebook [serve] [--config PATH]"),
        "{usage}"
    );
}

#[test]
fn a_clean_stop_removes_the_socket() {
    let scratch = Scratch::new();
    with_vault(&scratch);
    let mut host = Host::start(&scratch);
    assert!(scratch.socket().exists());
    let killed = Command::new("kill")
        .args(["-TERM", &host.child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    host.wait_for("notebook: stopped");
    let status = host.child.wait().unwrap();
    assert!(status.success(), "{status}");
    assert!(!scratch.socket().exists(), "the socket is still there");
}
