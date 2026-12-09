//! The `ikigai-notebook` binary: `serve` (the default) with `--config PATH`.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ikigai_core::Kernel;
use ikigai_notebook::{
    anonymous_capability, load, page_routes, parse_args, root_changes, Config, Flags, Roots,
    SourceOnly,
};

/// How often the config file is checked for added or removed roots.
const RELOAD_EVERY: Duration = Duration::from_millis(250);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(sentence) => {
            eprintln!("{sentence}");
            ExitCode::FAILURE
        }
    }
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn run() -> Result<(), String> {
    let flags = parse_args(std::env::args().skip(1))?;
    let path = match &flags.config {
        Some(path) => path.clone(),
        None => ikigai_notebook::default_config_path().ok_or(
            "notebook: there is no config home (neither HOME nor XDG_CONFIG_HOME is set); pass `--config PATH`.",
        )?,
    };
    let config = load(&path, &flags)?;
    let roots = Arc::new(Roots::new(&config.roots));

    let socket_kernel = Arc::new(Kernel::new(roots.clone()));
    let listener = ikigai_ipc::bind(&config.socket).map_err(|e| {
        format!(
            "notebook: cannot bind the socket at {}: {e}.",
            config.socket.display()
        )
    })?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("notebook: cannot start the async runtime: {e}."))?;
    let tcp = runtime
        .block_on(tokio::net::TcpListener::bind(config.bind))
        .map_err(|e| format!("notebook: cannot listen on {}: {e}.", config.bind))?;
    let page_addr = tcp
        .local_addr()
        .map_err(|e| format!("notebook: cannot read the page door's address: {e}."))?;

    for (name, dir) in &config.roots {
        say(&format!("notebook: root {name} at {}", dir.display()));
    }
    say(&format!("notebook: socket at {}", config.socket.display()));
    say(&format!("notebook: page door at http://{page_addr}/"));

    std::thread::spawn(move || {
        if let Err(e) = ikigai_ipc::serve_shared_on(socket_kernel, listener) {
            eprintln!("notebook: the socket door stopped: {e}.");
        }
    });
    let watched = roots.clone();
    std::thread::spawn(move || reload_roots(path, flags, config, watched));

    let page_kernel = Arc::new(Kernel::new(Arc::new(SourceOnly(roots))));
    let cap = anonymous_capability();
    let edge = ikigai_web::EdgeConfig {
        routes: page_routes(),
        ..Default::default()
    };
    runtime
        .block_on(ikigai_web::serve_with_listener(
            page_kernel,
            Arc::new(move |_| cap.clone()),
            tcp,
            edge,
        ))
        .map_err(|e| format!("notebook: the page door stopped: {e}."))
}

fn modified(path: &PathBuf) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Watch the config file and mount or unmount roots as their lines come and go. A file
/// that no longer reads keeps the roots already mounted and says why.
fn reload_roots(path: PathBuf, flags: Flags, mut config: Config, roots: Arc<Roots>) {
    let mut seen = modified(&path);
    let mut text = std::fs::read(&path).ok();
    loop {
        std::thread::sleep(RELOAD_EVERY);
        let now = modified(&path);
        let now_text = std::fs::read(&path).ok();
        if now == seen && now_text == text {
            continue;
        }
        seen = now;
        text = now_text;
        match load(&path, &flags) {
            Ok(next) => {
                let (added, removed) = root_changes(&config.roots, &next.roots);
                if added.is_empty() && removed.is_empty() {
                    continue;
                }
                roots.mount(&next.roots);
                for name in removed {
                    say(&format!("notebook: root {name} unmounted"));
                }
                for name in added {
                    say(&format!("notebook: root {name} mounted"));
                }
                config = next;
            }
            Err(sentence) => say(&format!("{sentence} The roots already mounted stay.")),
        }
    }
}
