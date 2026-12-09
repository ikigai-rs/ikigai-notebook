//! The modules the host mounts, in gonk's composition order: peers first, then modules, the
//! UI last. Mounting a module binds its endpoints in the host's kernel so its names answer;
//! no page uses them yet.
//!
//! Each module reads its own layered file from the config home (`notebook.store.toml`,
//! `notebook.log.toml`); nothing here reads an environment variable or names a format.

use std::path::Path;
use std::sync::Arc;

use ikigai_core::Space;

/// One mounted module: its crate's name and a name its space answers, for the catalog test.
pub struct Mounted {
    /// The crate, such as `ikigai-sparql`.
    pub module: &'static str,
    /// The space it binds.
    pub space: Arc<dyn Space>,
}

/// An HTTP transport that sends nothing. No network door is built in this item, so the
/// model and HTTP modules mount and describe themselves, and any request through them
/// answers that the host is offline.
struct Offline;

#[async_trait::async_trait]
impl ikigai_http::HttpTransport for Offline {
    async fn send(&self, _: ikigai_http::HttpRequest) -> Result<ikigai_http::HttpResponse, String> {
        Err("notebook: this host has no network transport yet, so it sends no HTTP request".into())
    }
}

/// Every module the lock holds, as spaces, in composition order. `config_home` is the
/// directory of the config file; `data_home` is where the store keeps its bytes.
pub fn modules(config_home: &Path, data_home: &Path) -> Result<Vec<Mounted>, String> {
    let app = Some(crate::FAMILY);
    // The dataset defaults to `<data home>/notebook/store`, never the shared `<data home>/store`
    // another host on the machine may already hold open.
    let store_config =
        ikigai_store::StoreConfig::load_in(config_home, &data_home.join(crate::FAMILY), app)
            .map_err(|e| format!("notebook: the store's configuration does not read: {e}."))?;
    let store = ikigai_store::DurableStore::open(&store_config.path).map_err(|e| {
        format!(
            "notebook: the store at {} does not open: {e}.",
            store_config.path.display()
        )
    })?;
    let log_config =
        ikigai_log::load::complete_in(config_home, app, ikigai_log::LogConfig::default())
            .map_err(|e| format!("notebook: the log's configuration does not read: {e}."))?;
    let log = Arc::new(ikigai_log::LogHandle::new(
        Some(config_home.to_path_buf()),
        Some(crate::FAMILY.to_string()),
        log_config,
    ));
    let offline: Arc<dyn ikigai_http::HttpTransport> = Arc::new(Offline);
    let scripts = ikigai_script::SpaceConfig::new(
        Arc::new(ikigai_script::MemoryBackend::new()),
        ikigai_script::authority::same_for_all(ikigai_script::authority::Ceiling::nothing()),
    );
    let timers = ikigai_time::JobRegistry::new(
        Arc::new(ikigai_time::ThreadTimer),
        Arc::new(ikigai_core::SystemClock),
    );
    let mounted = |module: &'static str, space: Arc<dyn Space>| Mounted { module, space };
    Ok(vec![
        mounted("ikigai-store", Arc::new(ikigai_store::space(store))),
        mounted("ikigai-sparql", Arc::new(ikigai_sparql::space())),
        mounted("ikigai-shacl", Arc::new(ikigai_shacl::space())),
        mounted("ikigai-reason", Arc::new(ikigai_reason::space())),
        mounted("ikigai-jsonld", Arc::new(ikigai_jsonld::space())),
        mounted("ikigai-rdf", Arc::new(ikigai_rdf::space())),
        mounted("ikigai-fn", Arc::new(ikigai_fn::space())),
        mounted("ikigai-html", Arc::new(ikigai_html::space())),
        mounted("ikigai-markdown", Arc::new(ikigai_markdown::space())),
        mounted("ikigai-org", Arc::new(ikigai_org::space(Vec::new()))),
        mounted("ikigai-knowledge", Arc::new(ikigai_knowledge::space())),
        mounted(
            "ikigai-llm",
            Arc::new(ikigai_llm::space(
                offline.clone(),
                ikigai_llm::Registry::default(),
            )),
        ),
        mounted("ikigai-http", Arc::new(ikigai_http::space(offline))),
        mounted("ikigai-secret", Arc::new(ikigai_secret::default_space())),
        mounted("ikigai-lisp", Arc::new(ikigai_lisp::space())),
        mounted("ikigai-script", Arc::new(ikigai_script::space(scripts))),
        mounted("ikigai-log", Arc::new(ikigai_log::endpoints::space(log))),
        mounted("ikigai-diagram", Arc::new(ikigai_diagram::space())),
        mounted("ikigai-time", Arc::new(ikigai_time::space(timers))),
        mounted("ikigai-ui", Arc::new(ikigai_ui::space())),
    ])
}
