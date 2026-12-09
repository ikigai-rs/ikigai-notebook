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
        let mut child = Command::new(BIN)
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
        let mut stream = TcpStream::connect(self.page).unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            self.page
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let status = answer[9..12].parse().unwrap();
        let body = answer
            .split_once("\r\n\r\n")
            .map(|(_, b)| b.to_string())
            .unwrap_or_default();
        (status, body)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Run the host to its refusal and answer what it printed on stderr.
fn refusal(scratch: &Scratch) -> String {
    let out = Command::new(BIN)
        .arg("--config")
        .arg(scratch.config())
        .output()
        .unwrap();
    assert!(!out.status.success(), "the host refused to start");
    String::from_utf8(out.stderr)
        .unwrap()
        .trim_end()
        .to_string()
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
    text.push_str("notebook.colour = \"blue\"\n");
    std::fs::write(scratch.config(), text).unwrap();
    assert_eq!(
        refusal(&scratch),
        format!(
            "notebook: line 4 of {} sets the unknown key `notebook.colour`; remove it or correct its spelling.",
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
    let (status, body) = host.http("GET", "/file/root/vault/path/index.md");
    assert_eq!(status, 200);
    assert_eq!(
        body,
        std::fs::read_to_string(vault.join("index.md")).unwrap()
    );

    std::fs::write(vault.join("index.md"), "# Index\n\nChanged on disk.\n").unwrap();
    let (status, body) = host.http("GET", "/file/root/vault/path/index.md");
    assert_eq!(status, 200);
    assert_eq!(body, "# Index\n\nChanged on disk.\n");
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
