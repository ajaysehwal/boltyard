#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! The desktop shell. Each command forwards to the engine; behaviour belongs there, not here.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
};

use boltyard_core::{
    AutoPay, Channel, ConnectInfo, HoldInvoice, Invoice, NetworkSpec, NodeKind, NodeSpec, Offer,
    Payment,
};
use boltyard_engine::{
    DOWNLOADS, Engine, Exported, ImageSettings, ImportPlan, Imported, LncSession, NetworkState,
    NetworkSummary, NewLncSession, OpenApp, PlannedChannel, Route, SetupProgress, Snapshot,
    Statistics, Template, Terminal, TerminalInput, Tor, Tunnel, VersionChange, default_home, docs,
    newer_version,
};
use futures_util::StreamExt;
use tauri::{
    AppHandle, Emitter, Manager, RunEvent, State, WindowEvent, async_runtime::JoinHandle, ipc,
};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};
use tokio::sync::{Mutex as AsyncMutex, OnceCell, broadcast::error::RecvError, oneshot};

/// Connected on first use, so the window opens even when Docker is not running and a later call
/// succeeds once it is.
struct App {
    /// Held until the end, so that there is only one. Otherwise says why nothing can be done.
    open: CommandResult<OpenApp>,
    engine: OnceCell<Arc<Engine>>,
    logs: Mutex<HashMap<u32, JoinHandle<()>>>,
    terminals: AsyncMutex<HashMap<u32, TerminalInput>>,
    quit: AtomicU8,
    /// What the user picked last. The page never sees or sends a path, so it cannot reach files that
    /// the user did not choose.
    export_to: Mutex<Option<PathBuf>>,
    import_from: Mutex<Option<PathBuf>>,
}

/// Steps of [`App::quit`].
const RUNNING: u8 = 0;
const STOPPING: u8 = 1;
const STOPPED: u8 = 2;

type CommandResult<T> = Result<T, String>;

fn message(e: boltyard_core::Error) -> String {
    e.to_string()
}

impl App {
    fn new(open: CommandResult<OpenApp>) -> Self {
        Self {
            open,
            engine: OnceCell::default(),
            logs: Mutex::default(),
            terminals: AsyncMutex::default(),
            quit: AtomicU8::default(),
            export_to: Mutex::default(),
            import_from: Mutex::default(),
        }
    }

    async fn engine(&self, handle: &AppHandle) -> CommandResult<&Engine> {
        self.open.as_ref().map_err(Clone::clone)?;
        let connect = async || {
            let engine = Arc::new(Engine::new(&default_home()?).await?);
            let miner = engine.clone();
            tauri::async_runtime::spawn(async move { miner.auto_mine().await });
            let watcher = engine.clone();
            tauri::async_runtime::spawn(async move { watcher.watch_statistics().await });
            let payer = engine.clone();
            tauri::async_runtime::spawn(async move { payer.auto_pay().await });
            let mut events = engine.subscribe();
            let handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match events.recv().await {
                        Ok(event) => drop(handle.emit("engine", event)),
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => break,
                    }
                }
            });
            Ok(engine)
        };
        let engine = self.engine.get_or_try_init(connect).await;
        engine.map(|e| &**e).map_err(message)
    }

    /// Stops what this app shows as running. Without Docker there is nothing to stop.
    async fn stop_networks(&self) -> CommandResult<()> {
        match self.engine.get() {
            Some(engine) if engine.list().await.is_ok() => engine.shutdown().await.map_err(message),
            _ => Ok(()),
        }
    }
}

#[tauri::command]
async fn list(app: State<'_, App>, handle: AppHandle) -> CommandResult<Vec<NetworkSummary>> {
    app.engine(&handle).await?.list().await.map_err(message)
}

#[tauri::command]
async fn create(app: State<'_, App>, handle: AppHandle, spec: NetworkSpec) -> CommandResult<()> {
    app.engine(&handle).await?.create(&spec).map_err(message)
}

#[tauri::command]
async fn spec(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
) -> CommandResult<NetworkSpec> {
    app.engine(&handle).await?.spec(&network).map_err(message)
}

#[tauri::command]
async fn draft(
    app: State<'_, App>,
    handle: AppHandle,
    name: String,
    counts: Vec<(NodeKind, usize)>,
) -> CommandResult<NetworkSpec> {
    app.engine(&handle)
        .await?
        .draft(&name, &counts)
        .map_err(message)
}

#[tauri::command]
async fn templates(app: State<'_, App>, handle: AppHandle) -> CommandResult<&'static [Template]> {
    Ok(app.engine(&handle).await?.templates())
}

#[tauri::command]
async fn draft_template(
    app: State<'_, App>,
    handle: AppHandle,
    name: String,
    template: String,
) -> CommandResult<NetworkSpec> {
    let drafted = app.engine(&handle).await?.draft_template(&name, &template);
    drafted.map(|(spec, _)| spec).map_err(message)
}

#[tauri::command]
async fn set_up(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    channels: Vec<PlannedChannel>,
    progress: ipc::Channel<SetupProgress>,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .set_up(&network, &channels, |step| {
            // Fails only once the page is gone, and the network is still worth finishing.
            let _ = progress.send(step);
        })
        .await
        .map_err(message)
}

#[tauri::command]
async fn draft_node(
    app: State<'_, App>,
    handle: AppHandle,
    kind: NodeKind,
    taken: Vec<String>,
) -> CommandResult<NodeSpec> {
    app.engine(&handle)
        .await?
        .draft_node(kind, &taken)
        .map_err(message)
}

#[tauri::command]
async fn add_node(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: NodeSpec,
    update: bool,
) -> CommandResult<()> {
    let engine = app.engine(&handle).await?;
    match update {
        true => engine.add_node_and_update(&network, node),
        false => engine.add_node(&network, node),
    }
    .map_err(message)
}

#[tauri::command]
fn version_changes(nodes: Vec<NodeSpec>) -> Vec<VersionChange> {
    boltyard_engine::version_changes(&nodes)
}

#[tauri::command]
async fn configure_node(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: NodeSpec,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .configure_node(&network, node)
        .map_err(message)
}

#[tauri::command]
async fn default_command(
    app: State<'_, App>,
    handle: AppHandle,
    kind: NodeKind,
) -> CommandResult<String> {
    Ok(app.engine(&handle).await?.default_command(kind))
}

#[tauri::command]
async fn remove_node(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .remove_node(&network, &node)
        .await
        .map_err(message)
}

#[tauri::command]
async fn start_node(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .start_node(&network, &node)
        .await
        .map_err(message)
}

#[tauri::command]
async fn stop_node(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .stop_node(&network, &node)
        .await
        .map_err(message)
}

#[tauri::command]
async fn restart_node(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .restart_node(&network, &node)
        .await
        .map_err(message)
}

/// Opens an address in the browser. Not a command, so that the page can never choose the address.
fn browse(address: &str) -> CommandResult<()> {
    let program = match std::env::consts::OS {
        "macos" => "open",
        "windows" => "explorer",
        _ => "xdg-open",
    };
    let mut browser = std::process::Command::new(program)
        .arg(address)
        .spawn()
        .map_err(|e| format!("cannot open the browser: {e}"))?;
    // It ends right away, and has to be waited for to be gone.
    std::thread::spawn(move || browser.wait());
    Ok(())
}

/// Shows a node's web interface in the browser.
#[tauri::command]
async fn open_web(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<()> {
    let web = app.engine(&handle).await?.web(&network, &node).await;
    browse(&web.map_err(message)?.url)
}

#[tauri::command]
async fn tunnel(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<Option<Tunnel>> {
    app.engine(&handle)
        .await?
        .tunnel(&network, &node)
        .await
        .map_err(message)
}

#[tauri::command]
async fn open_tunnel(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<Tunnel> {
    app.engine(&handle)
        .await?
        .open_tunnel(&network, &node)
        .await
        .map_err(message)
}

#[tauri::command]
async fn close_tunnel(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .close_tunnel(&network, &node)
        .await
        .map_err(message)
}

#[tauri::command]
async fn tor(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<Option<Tor>> {
    app.engine(&handle)
        .await?
        .tor(&network, &node)
        .await
        .map_err(message)
}

#[tauri::command]
async fn set_tor(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    on: bool,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .set_tor(&network, &node, on)
        .await
        .map_err(message)
}

#[tauri::command]
async fn cashu(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<boltyard_engine::CashuMint> {
    app.engine(&handle)
        .await?
        .cashu(&network, &node)
        .await
        .map_err(message)
}

#[tauri::command]
async fn set_cashu(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    on: bool,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .set_cashu(&network, &node, on)
        .await
        .map_err(message)
}

#[tauri::command]
async fn set_cashu_tunnel(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    on: bool,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .set_cashu_tunnel(&network, &node, on)
        .await
        .map_err(message)
}

#[tauri::command]
async fn lndhub(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<boltyard_engine::LndHub> {
    app.engine(&handle)
        .await?
        .lndhub(&network, &node)
        .await
        .map_err(message)
}

#[tauri::command]
async fn set_lndhub(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    on: bool,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .set_lndhub(&network, &node, on)
        .await
        .map_err(message)
}

#[tauri::command]
async fn set_lndhub_tunnel(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    on: bool,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .set_lndhub_tunnel(&network, &node, on)
        .await
        .map_err(message)
}

#[tauri::command]
async fn add_hub_account(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    label: String,
) -> CommandResult<String> {
    app.engine(&handle)
        .await?
        .add_hub_account(&network, &node, &label)
        .await
        .map_err(message)
}

#[tauri::command]
async fn fund_hub_account(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    login: String,
    sats: u64,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .fund_hub_account(&network, &node, &login, sats)
        .await
        .map_err(message)
}

#[tauri::command]
async fn set_lnc(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    on: bool,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .set_lnc(&network, &node, on)
        .await
        .map_err(message)
}

#[tauri::command]
async fn lnc_sessions(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<Vec<LncSession>> {
    app.engine(&handle)
        .await?
        .lnc_sessions(&network, &node)
        .await
        .map_err(message)
}

#[tauri::command]
async fn add_lnc_session(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    session: NewLncSession,
) -> CommandResult<LncSession> {
    app.engine(&handle)
        .await?
        .add_lnc_session(&network, &node, &session)
        .await
        .map_err(message)
}

#[tauri::command]
async fn revoke_lnc_session(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    id: String,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .revoke_lnc_session(&network, &node, &id)
        .await
        .map_err(message)
}

#[tauri::command]
async fn snapshots(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
) -> CommandResult<Vec<Snapshot>> {
    app.engine(&handle)
        .await?
        .snapshots(&network)
        .map_err(message)
}

#[tauri::command]
async fn save_snapshot(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    name: String,
    layout: Option<String>,
) -> CommandResult<Snapshot> {
    app.engine(&handle)
        .await?
        .save_snapshot(&network, &name, layout)
        .await
        .map_err(message)
}

#[tauri::command]
async fn restore_snapshot(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    name: String,
) -> CommandResult<Option<String>> {
    app.engine(&handle)
        .await?
        .restore_snapshot(&network, &name)
        .await
        .map_err(message)
}

#[tauri::command]
async fn rename_snapshot(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    from: String,
    to: String,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .rename_snapshot(&network, &from, &to)
        .await
        .map_err(message)
}

#[tauri::command]
async fn remove_snapshot(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    name: String,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .remove_snapshot(&network, &name)
        .await
        .map_err(message)
}

/// Shows a system dialog for a file, and waits until the user picks one or cancels.
async fn pick(
    handle: &AppHandle,
    show: impl FnOnce(FileDialogBuilder<tauri::Wry>, Box<dyn FnOnce(Option<FilePath>) + Send>),
) -> CommandResult<Option<PathBuf>> {
    let mut dialog = handle.dialog().file().add_filter("Network", &["zip"]);
    if let Some(window) = handle.get_webview_window("main") {
        dialog = dialog.set_parent(&window);
    }
    let (picked, answer) = oneshot::channel();
    show(dialog, Box::new(move |path| drop(picked.send(path))));
    let path = answer.await.ok().flatten();
    path.map(|p| p.into_path().map_err(|e| e.to_string()))
        .transpose()
}

/// Asks where to save an export. False if the user cancels.
#[tauri::command]
async fn pick_export(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
) -> CommandResult<bool> {
    let path = pick(&handle, |dialog, done| {
        dialog
            .set_title(format!("Export {network}"))
            .set_file_name(format!("{network}.boltyard.zip"))
            .save_file(done)
    })
    .await?;
    let picked = path.is_some();
    *app.export_to.lock().expect("path poisoned") = path;
    Ok(picked)
}

/// Writes to the file that was picked last, once.
#[tauri::command]
async fn export(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    layout: Option<String>,
) -> CommandResult<Exported> {
    let path = app.export_to.lock().expect("path poisoned").take();
    let path = path.ok_or("choose a file first")?;
    app.engine(&handle)
        .await?
        .export(&network, &path, layout)
        .await
        .map_err(message)
}

/// Asks for a file and says what importing it would do. Nothing if the user cancels.
#[tauri::command]
async fn pick_import(app: State<'_, App>, handle: AppHandle) -> CommandResult<Option<ImportPlan>> {
    let engine = app.engine(&handle).await?;
    let path = pick(&handle, |dialog, done| {
        dialog
            .set_title("Choose an export of Boltyard or Polar")
            .pick_file(done)
    })
    .await?;
    let Some(path) = path else { return Ok(None) };
    let plan = engine.plan_import(&path).await.map_err(message)?;
    *app.import_from.lock().expect("path poisoned") = Some(path);
    Ok(Some(plan))
}

/// Imports the file that was picked last.
#[tauri::command]
async fn import(app: State<'_, App>, handle: AppHandle, name: String) -> CommandResult<Imported> {
    let path = app.import_from.lock().expect("path poisoned").clone();
    let path = path.ok_or("choose a file first")?;
    app.engine(&handle)
        .await?
        .import(&path, Some(&name))
        .await
        .map_err(message)
}

#[tauri::command]
async fn duplicate(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    name: String,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .duplicate(&network, &name)
        .await
        .map_err(message)
}

#[tauri::command]
async fn rename_node(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    name: String,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .rename_node(&network, &node, &name)
        .await
        .map_err(message)
}

#[tauri::command]
async fn images(app: State<'_, App>, handle: AppHandle) -> CommandResult<Vec<ImageSettings>> {
    app.engine(&handle).await?.images().map_err(message)
}

#[tauri::command]
async fn available_versions(
    app: State<'_, App>,
    handle: AppHandle,
    kind: NodeKind,
) -> CommandResult<Vec<String>> {
    app.engine(&handle)
        .await?
        .available_versions(kind)
        .await
        .map_err(message)
}

/// Works without Docker, like the rest of the settings that belong to the app.
#[tauri::command]
async fn check_for_updates() -> CommandResult<Option<String>> {
    newer_version().await.map_err(message)
}

/// Shows the latest release in the browser.
#[tauri::command]
fn open_downloads() -> CommandResult<()> {
    browse(DOWNLOADS)
}

#[tauri::command]
async fn set_default_version(
    app: State<'_, App>,
    handle: AppHandle,
    kind: NodeKind,
    version: Option<String>,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .set_default_version(kind, version)
        .map_err(message)
}

#[tauri::command]
async fn pull(
    app: State<'_, App>,
    handle: AppHandle,
    kind: NodeKind,
    version: String,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .pull(kind, &version)
        .await
        .map_err(message)
}

#[tauri::command]
async fn connect_info(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<ConnectInfo> {
    app.engine(&handle)
        .await?
        .connect_info(&network, &node)
        .await
        .map_err(message)
}

#[tauri::command]
async fn save_keys(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<PathBuf> {
    app.engine(&handle)
        .await?
        .save_keys(&network, &node)
        .await
        .map_err(message)
}

/// Opens one of the pages about the APIs of an implementation in the browser.
#[tauri::command]
fn open_docs(kind: NodeKind, label: String) -> CommandResult<()> {
    let page = docs(kind).into_iter().find(|page| page.label == label);
    browse(&page.ok_or("there is no such page")?.value)
}

#[tauri::command]
async fn network_state(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
) -> CommandResult<NetworkState> {
    app.engine(&handle)
        .await?
        .state(&network)
        .await
        .map_err(message)
}

#[tauri::command]
async fn up(app: State<'_, App>, handle: AppHandle, network: String) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .up(&network)
        .await
        .map_err(message)
}

#[tauri::command]
async fn down(app: State<'_, App>, handle: AppHandle, network: String) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .down(&network)
        .await
        .map_err(message)
}

#[tauri::command]
async fn remove(app: State<'_, App>, handle: AppHandle, network: String) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .remove(&network)
        .await
        .map_err(message)
}

#[tauri::command]
async fn mine(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    blocks: u32,
) -> CommandResult<u32> {
    app.engine(&handle)
        .await?
        .mine(&network, blocks)
        .await
        .map_err(message)
}

#[tauri::command]
async fn set_auto_mine(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    every: Option<u32>,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .set_auto_mine(&network, every)
        .map_err(message)
}

#[tauri::command]
async fn set_auto_pay(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    payments: Option<AutoPay>,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .set_auto_pay(&network, payments)
        .map_err(message)
}

#[tauri::command]
async fn fund(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    sats: u64,
) -> CommandResult<()> {
    app.engine(&handle)
        .await?
        .fund(&network, &node, sats)
        .await
        .map_err(message)
}

#[tauri::command]
async fn open_channel(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    from: String,
    to: String,
    sats: u64,
) -> CommandResult<Channel> {
    app.engine(&handle)
        .await?
        .open_channel(&network, &from, &to, sats)
        .await
        .map_err(message)
}

#[tauri::command]
async fn close_channel(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    outpoint: String,
    force: bool,
) -> CommandResult<()> {
    let engine = app.engine(&handle).await?;
    engine
        .close_channel(&network, &node, &outpoint, force)
        .await
        .map_err(message)
}

#[tauri::command]
async fn create_invoice(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    sats: u64,
    memo: String,
    hold: bool,
) -> CommandResult<Invoice> {
    let msat = sats.checked_mul(1000).ok_or("amount is too large")?;
    let engine = app.engine(&handle).await?;
    let created = match hold {
        true => {
            engine
                .create_hold_invoice(&network, &node, msat, &memo)
                .await
        }
        false => engine.create_invoice(&network, &node, msat, &memo).await,
    };
    created.map_err(message)
}

#[tauri::command]
async fn hold_invoices(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
) -> CommandResult<Vec<HoldInvoice>> {
    let engine = app.engine(&handle).await?;
    engine.hold_invoices(&network, &node).await.map_err(message)
}

#[tauri::command]
async fn settle_invoice(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    hash: String,
) -> CommandResult<()> {
    let engine = app.engine(&handle).await?;
    let settled = engine.settle_invoice(&network, &node, &hash).await;
    settled.map_err(message)
}

#[tauri::command]
async fn cancel_invoice(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    hash: String,
) -> CommandResult<()> {
    let engine = app.engine(&handle).await?;
    let canceled = engine.cancel_invoice(&network, &node, &hash).await;
    canceled.map_err(message)
}

#[tauri::command]
async fn pay_invoice(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    bolt11: String,
) -> CommandResult<Payment> {
    app.engine(&handle)
        .await?
        .pay_invoice(&network, &node, &bolt11)
        .await
        .map_err(message)
}

fn msat(sats: Option<u64>) -> CommandResult<Option<u64>> {
    let msat = |sats: u64| sats.checked_mul(1000).ok_or("amount is too large".into());
    sats.map(msat).transpose()
}

/// Without `sats`, whoever pays the offer decides.
#[tauri::command]
async fn create_offer(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    sats: Option<u64>,
    memo: String,
) -> CommandResult<Offer> {
    let msat = msat(sats)?;
    let engine = app.engine(&handle).await?;
    let created = engine.create_offer(&network, &node, msat, &memo).await;
    created.map_err(message)
}

/// What an offer asks for, read by the node that is about to pay it.
#[tauri::command]
async fn decode_offer(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    bolt12: String,
) -> CommandResult<Offer> {
    let engine = app.engine(&handle).await?;
    let offer = engine.decode_offer(&network, &node, &bolt12).await;
    offer.map_err(message)
}

/// `sats` is for an offer that leaves the amount open.
#[tauri::command]
async fn pay_offer(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
    node: String,
    bolt12: String,
    sats: Option<u64>,
) -> CommandResult<Payment> {
    let msat = msat(sats)?;
    let engine = app.engine(&handle).await?;
    let paid = engine.pay_offer(&network, &node, &bolt12, msat).await;
    paid.map_err(message)
}

/// `None` until the first reading. Asking starts to count.
#[tauri::command]
async fn statistics(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
) -> CommandResult<Option<Statistics>> {
    app.engine(&handle)
        .await?
        .statistics(&network)
        .map_err(message)
}

#[tauri::command]
async fn reset_statistics(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
) -> CommandResult<()> {
    app.engine(&handle).await?.reset_statistics(&network);
    Ok(())
}

#[tauri::command]
async fn payments(
    app: State<'_, App>,
    handle: AppHandle,
    network: String,
) -> CommandResult<Vec<Route>> {
    app.engine(&handle)
        .await?
        .payments(&network)
        .await
        .map_err(message)
}

/// Streams logs in batches, because one message per line would flood the webview.
#[tauri::command]
async fn start_logs(
    app: State<'_, App>,
    handle: AppHandle,
    id: u32,
    network: String,
    node: String,
    lines: ipc::Channel<Vec<String>>,
) -> CommandResult<()> {
    let stream = app
        .engine(&handle)
        .await?
        .logs(&network, &node, 500, true)
        .map_err(message)?;
    let task = tauri::async_runtime::spawn(async move {
        let mut batches = stream.ready_chunks(500);
        while let Some(batch) = batches.next().await {
            let text = batch
                .into_iter()
                .map(|l| l.unwrap_or_else(message))
                .collect();
            if lines.send(text).is_err() {
                break;
            }
        }
    });
    app.logs.lock().expect("log map poisoned").insert(id, task);
    Ok(())
}

#[tauri::command]
fn stop_logs(app: State<'_, App>, id: u32) {
    if let Some(task) = app.logs.lock().expect("log map poisoned").remove(&id) {
        task.abort();
    }
}

/// Opens a shell in a node's container. An empty message tells the page that it has ended.
#[tauri::command]
async fn open_terminal(
    app: State<'_, App>,
    handle: AppHandle,
    id: u32,
    network: String,
    node: String,
    output: ipc::Channel<ipc::InvokeResponseBody>,
) -> CommandResult<()> {
    let terminal = app
        .engine(&handle)
        .await?
        .terminal(&network, &node)
        .await
        .map_err(message)?;
    let Terminal {
        output: mut chunks,
        input,
    } = terminal;
    app.terminals.lock().await.insert(id, input);
    tauri::async_runtime::spawn(async move {
        while let Some(Ok(chunk)) = chunks.next().await {
            if output.send(ipc::InvokeResponseBody::Raw(chunk)).is_err() {
                return;
            }
        }
        let _ = output.send(ipc::InvokeResponseBody::Raw(Vec::new()));
    });
    Ok(())
}

#[tauri::command]
async fn write_terminal(app: State<'_, App>, id: u32, data: String) -> CommandResult<()> {
    match app.terminals.lock().await.get_mut(&id) {
        Some(terminal) => terminal.write(data.as_bytes()).await.map_err(message),
        None => Ok(()),
    }
}

#[tauri::command]
async fn resize_terminal(
    app: State<'_, App>,
    id: u32,
    columns: u16,
    rows: u16,
) -> CommandResult<()> {
    match app.terminals.lock().await.get_mut(&id) {
        Some(terminal) => terminal.resize(columns, rows).await.map_err(message),
        None => Ok(()),
    }
}

#[tauri::command]
async fn close_terminal(app: State<'_, App>, id: u32) -> CommandResult<()> {
    let terminal = app.terminals.lock().await.remove(&id);
    if let Some(terminal) = terminal {
        terminal.close().await;
    }
    Ok(())
}

/// Quits once every network has stopped. The page shows the progress, and an error if one fails.
fn quit(handle: &AppHandle) {
    let app = handle.state::<App>();
    let first = app
        .quit
        .compare_exchange(RUNNING, STOPPING, Ordering::SeqCst, Ordering::SeqCst);
    if first.is_err() {
        return;
    }
    let handle = handle.clone();
    tauri::async_runtime::spawn(async move {
        let _ = handle.emit("quitting", None::<String>);
        match handle.state::<App>().stop_networks().await {
            Ok(()) => quit_now(handle),
            Err(e) => drop(handle.emit("quitting", e)),
        }
    });
}

/// Leaves nodes running that have not stopped yet.
#[tauri::command]
fn quit_now(handle: AppHandle) {
    handle.state::<App>().quit.store(STOPPED, Ordering::SeqCst);
    handle.exit(0);
}

fn on_event(handle: &AppHandle, event: RunEvent) {
    let app = handle.state::<App>();
    let stopped = app.quit.load(Ordering::SeqCst) == STOPPED;
    match event {
        // The window stays open to show the progress.
        RunEvent::WindowEvent {
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } if !stopped => {
            api.prevent_close();
            quit(handle);
        }
        RunEvent::ExitRequested { api, .. } if !stopped => {
            api.prevent_exit();
            quit(handle);
        }
        // Quitting from the Dock or logging out on macOS cannot be prevented, only delayed.
        RunEvent::Exit if !stopped => {
            for window in handle.webview_windows().values() {
                let _ = window.hide();
            }
            if let Err(e) = tauri::async_runtime::block_on(app.stop_networks()) {
                eprintln!("could not stop every network: {e}");
            }
        }
        _ => {}
    }
}

/// The default menu, except that Quit can wait. The one from the system ends the app at once.
#[cfg(target_os = "macos")]
fn menu(handle: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem};

    let menu = Menu::default(handle)?;
    if let Some(app) = menu.items()?.first().and_then(|item| item.as_submenu()) {
        app.remove_at(app.items()?.len() - 1)?;
        let label = format!("Quit {}", handle.package_info().name);
        app.append(&MenuItem::with_id(
            handle,
            "quit",
            label,
            true,
            Some("Cmd+Q"),
        )?)?;
    }
    Ok(menu)
}

const ALREADY_OPEN: &str = "Boltyard is already open.";

/// Says that the app is open already, and quits.
fn give_way(handle: &AppHandle) {
    for window in handle.webview_windows().values() {
        let _ = window.hide();
    }
    let quitting = handle.clone();
    let dialog = handle.dialog().message(ALREADY_OPEN).title("Boltyard");
    dialog.show(move |_| quit_now(quitting));
}

fn main() {
    let open = default_home().and_then(|home| OpenApp::claim(&home));
    let is_second = matches!(open, Ok(None));
    let open = open.map_err(message);
    let open = open.and_then(|open| open.ok_or_else(|| ALREADY_OPEN.into()));
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.menu(menu).on_menu_event(|handle, event| {
        if event.id() == "quit" {
            quit(handle);
        }
    });
    builder
        .plugin(tauri_plugin_dialog::init())
        .manage(App::new(open))
        .setup(move |app| {
            if is_second {
                give_way(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list,
            create,
            templates,
            draft_template,
            set_up,
            network_state,
            up,
            down,
            remove,
            mine,
            set_auto_mine,
            set_auto_pay,
            statistics,
            reset_statistics,
            fund,
            open_channel,
            close_channel,
            create_invoice,
            hold_invoices,
            settle_invoice,
            cancel_invoice,
            pay_invoice,
            create_offer,
            decode_offer,
            pay_offer,
            payments,
            start_logs,
            stop_logs,
            images,
            available_versions,
            check_for_updates,
            open_downloads,
            set_default_version,
            spec,
            draft,
            draft_node,
            add_node,
            version_changes,
            configure_node,
            default_command,
            remove_node,
            start_node,
            stop_node,
            restart_node,
            rename_node,
            open_web,
            tunnel,
            open_tunnel,
            close_tunnel,
            tor,
            set_tor,
            cashu,
            set_cashu,
            set_cashu_tunnel,
            lndhub,
            set_lndhub,
            set_lndhub_tunnel,
            add_hub_account,
            fund_hub_account,
            set_lnc,
            lnc_sessions,
            add_lnc_session,
            revoke_lnc_session,
            snapshots,
            save_snapshot,
            restore_snapshot,
            rename_snapshot,
            remove_snapshot,
            pick_export,
            export,
            pick_import,
            import,
            duplicate,
            pull,
            connect_info,
            save_keys,
            open_docs,
            open_terminal,
            write_terminal,
            resize_terminal,
            close_terminal,
            quit_now
        ])
        .build(tauri::generate_context!())
        .expect("failed to start Boltyard")
        .run(on_event);
}

/// What the page sends must be what the commands above expect.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_what_the_page_sends() {
        let counts = r#"[["lnd",2],["cln",1]]"#;
        let counts: Vec<(NodeKind, usize)> = serde_json::from_str(counts).unwrap();
        assert_eq!(counts, [(NodeKind::Lnd, 2), (NodeKind::Cln, 1)]);

        let channel = r#"{"from":"alice","to":"bob","capacity_sat":1000000,"push_sat":500000}"#;
        let channel: PlannedChannel = serde_json::from_str(channel).unwrap();
        assert_eq!(
            (channel.capacity_sat, channel.push_sat),
            (1_000_000, 500_000)
        );

        let spec = r#"{"name":"demo","node":[
            {"name":"bitcoind","kind":"bitcoind","version":"31.3"},
            {"name":"alice","kind":"lnd","args":["--alias=a b"],"env":{"A":"1"}}]}"#;
        let spec: NetworkSpec = serde_json::from_str(spec).unwrap();
        spec.validate().unwrap();
        assert_eq!(spec.nodes[1].args, ["--alias=a b"]);
    }
}
