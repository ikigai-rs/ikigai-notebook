//! The `ikigai-notebook` binary: `serve` (the default) with `--config PATH`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ikigai_notebook::{
    anonymous_capability, edge_config, host_kernel, load, page_kernel, parse_args, root_changes,
    Command, Config, Flags, Roots, USAGE,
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
    let flags = match parse_args(std::env::args().skip(1))? {
        Command::Help => {
            say(USAGE);
            return Ok(());
        }
        Command::Serve(flags) => flags,
    };
    let named = flags.config.is_some();
    let path = match &flags.config {
        Some(path) => path.clone(),
        None => ikigai_notebook::default_config_path().ok_or(
            "notebook: there is no config home (neither HOME nor XDG_CONFIG_HOME is set); pass `--config PATH`.",
        )?,
    };
    let config = load(&path, &flags, named)?;
    let config_home = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let data_home = ikigai_core::config::data_home().ok_or(
        "notebook: there is no data home for the store (HOME is not set); set `path` in notebook.store.toml.",
    )?;
    let roots = Arc::new(Roots::new(&config.roots));
    let modules = ikigai_notebook::mounts::modules(&config_home, &data_home)?;
    let socket_kernel = Arc::new(host_kernel(roots.clone(), modules));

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

    // The stop signal is caught from before the banner, so a `SIGTERM` sent as soon as the
    // host says it is up is a clean stop.
    let mut term = runtime
        .block_on(async {
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        })
        .map_err(|e| format!("notebook: cannot catch the stop signal: {e}."))?;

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
    let socket = config.socket.clone();
    let watched = roots.clone();
    std::thread::spawn(move || reload_roots(path, flags, config, watched));

    let page_kernel = Arc::new(page_kernel(roots));
    let cap = anonymous_capability();
    let served = runtime.block_on(async move {
        let door = ikigai_web::serve_with_listener(
            page_kernel,
            Arc::new(move |_| cap.clone()),
            tcp,
            edge_config(),
        );
        tokio::select! {
            stopped = door => stopped
                .map_err(|e| format!("notebook: the page door stopped: {e}.")),
            _ = tokio::signal::ctrl_c() => Ok(()),
            _ = term.recv() => Ok(()),
        }
    });
    // A clean stop removes the socket it bound. The `.lock` beside it stays: `ikigai-ipc`
    // orders binders of one path with it, and removing it would reopen that race.
    let _ = std::fs::remove_file(&socket);
    if served.is_ok() {
        say("notebook: stopped");
    }
    served
}

fn modified(path: &PathBuf) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Watch the config file and mount or unmount roots as their lines come and go. A file
/// that no longer reads keeps the roots already mounted and says why on stderr.
fn reload_roots(path: PathBuf, flags: Flags, mut config: Config, roots: Arc<Roots>) {
    let named = flags.config.is_some();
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
        match load(&path, &flags, named) {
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
            Err(sentence) => eprintln!("{sentence} The roots already mounted stay."),
        }
    }
}
