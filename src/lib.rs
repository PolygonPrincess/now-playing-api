pub mod clipboard;
pub mod config;
pub mod media;
pub(crate) mod obs_ffi;
pub mod obs_ui;
pub mod server;

use config::Config;
use media::{ArtworkCache, TrackHistory, TrackInfo};
use obs_ui::{ActionStatus, ObsUiHandle, UiSharedContext};
use server::{build_router, AppState};
use std::ffi::{c_char, c_void};
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

include!(concat!(env!("OUT_DIR"), "/obs_ver.rs"));

const MODULE_NAME: &[u8] = b"Now Playing API\0";
const MODULE_DESCRIPTION: &[u8] =
    b"Cross-platform, player-agnostic HTTP API exposing current track metadata and album art.\0";
const MODULE_AUTHOR: &[u8] = b"obs-now-playing-api contributors\0";

const SHUTDOWN_WAIT_TIMEOUT: Duration = Duration::from_secs(2);
const REFRESH_WAIT_TIMEOUT: Duration = Duration::from_millis(300);
const REBIND_GRACE_TIMEOUT: Duration = Duration::from_millis(1500);
const REBIND_WAIT_TIMEOUT: Duration = Duration::from_millis(500);

static OBS_MODULE_POINTER: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static SERVER_HANDLE: OnceLock<Mutex<Option<ServerHandle>>> = OnceLock::new();

enum MonitorCommand {
    Refresh,
    Shutdown,
}

pub(crate) enum HttpCommand {
    Rebind { host: String, port: u16 },
}

struct ServerHandle {
    cancel: CancellationToken,
    wake_tx: Option<mpsc::Sender<MonitorCommand>>,
    http_cmd_tx: Option<tokio::sync::mpsc::UnboundedSender<HttpCommand>>,
    monitor_done_rx: Receiver<()>,
    http_done_rx: Receiver<()>,
    monitor_thread: Option<JoinHandle<()>>,
    http_thread: Option<JoinHandle<()>>,
    ui_handle: Option<ObsUiHandle>,
}

struct CompletionSignal(SyncSender<()>);

impl Drop for CompletionSignal {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerStatus {
    Starting,
    Listening(String),
    BindFailed { address: String, error: String },
}

struct BlogFieldVisitor {
    message: Option<String>,
    fields: Vec<String>,
}

impl BlogFieldVisitor {
    fn new() -> Self {
        Self {
            message: None,
            fields: Vec::new(),
        }
    }

    fn push_field(&mut self, field: &tracing::field::Field, value: String) {
        if field.name() == "message" {
            self.message = Some(value);
        } else {
            self.fields.push(format!("{}={}", field.name(), value));
        }
    }

    fn format(self) -> String {
        match (self.message, self.fields.is_empty()) {
            (Some(msg), true) => msg,
            (Some(msg), false) => format!("{msg} ({})", self.fields.join(", ")),
            (None, false) => self.fields.join(", "),
            (None, true) => String::new(),
        }
    }
}

impl tracing::field::Visit for BlogFieldVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.push_field(field, format!("{value:?}"));
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.push_field(field, value.to_string());
    }

    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        self.push_field(field, value.to_string());
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.push_field(field, value.to_string());
    }

    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        self.push_field(field, value.to_string());
    }

    fn record_f64(&mut self, field: &tracing::field::Field, value: f64) {
        self.push_field(field, value.to_string());
    }
}

struct ObsBlogLayer {
    blog_fn: obs_ffi::ObsBlogFn,
}

impl<S> tracing_subscriber::Layer<S> for ObsBlogLayer
where
    S: tracing::Subscriber,
{
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let level = match *event.metadata().level() {
            tracing::Level::ERROR => obs_ffi::LOG_ERROR,
            tracing::Level::WARN => obs_ffi::LOG_WARNING,
            tracing::Level::INFO => obs_ffi::LOG_INFO,
            tracing::Level::DEBUG | tracing::Level::TRACE => obs_ffi::LOG_DEBUG,
        };

        let mut visitor = BlogFieldVisitor::new();
        event.record(&mut visitor);
        let formatted = visitor.format();
        if !formatted.is_empty() {
            obs_ffi::write_blog(self.blog_fn, level, &formatted);
        }
    }
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("obs_now_playing_api=info"));

    if let Some(blog_fn) = unsafe { obs_ffi::resolve_blog() } {
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(ObsBlogLayer { blog_fn })
            .try_init();
    } else {
        let _ = tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_env_filter(filter)
            .with_target(false)
            .try_init();
    }
}

pub(crate) fn should_broadcast_track(prev: &TrackInfo, next: &TrackInfo) -> bool {
    next.status == "Playing"
        || prev.status != next.status
        || prev.artist != next.artist
        || prev.title != next.title
        || prev.album != next.album
        || prev.art_url != next.art_url
        || prev.player != next.player
        || (prev.length - next.length).abs() > f64::EPSILON
        || prev.update_interval != next.update_interval
        || (next.status == "Paused" && (prev.position - next.position).abs() >= 0.5)
}

fn run_monitor_loop(
    config_lock: Arc<RwLock<Config>>,
    poll_gen: Arc<(Mutex<u64>, Condvar)>,
    state: AppState,
    cancel: CancellationToken,
    wake_rx: Receiver<MonitorCommand>,
    _done: CompletionSignal,
) {
    let mut backend = media::create_backend();

    loop {
        if cancel.is_cancelled() {
            break;
        }

        let cfg = config_lock
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        let poll_interval = cfg.poll_duration();

        let result = backend.poll(&cfg, &state.art_cache);
        let next_track = result.track;
        let should_emit = {
            let mut guard = state.track.write().unwrap_or_else(|e| e.into_inner());
            let emit = should_broadcast_track(&guard, &next_track);
            *guard = next_track.clone();
            emit
        };

        if let Ok(mut history) = state.history.write() {
            history.record(&next_track);
        }
        if let Ok(mut guard) = state.detected_players.write() {
            *guard = result.players;
        }
        if should_emit {
            let _ = state.events_tx.send(next_track);
        }

        {
            let (lock, cvar) = &*poll_gen;
            if let Ok(mut gen_guard) = lock.lock() {
                *gen_guard = gen_guard.wrapping_add(1);
                cvar.notify_all();
            }
        }

        match wake_rx.recv_timeout(poll_interval) {
            Ok(MonitorCommand::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(MonitorCommand::Refresh) | Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn set_server_status(status_lock: &RwLock<ServerStatus>, next: ServerStatus) {
    if let Ok(mut guard) = status_lock.write() {
        *guard = next;
    }
}

fn notify_status_gen(status_gen: &(Mutex<u64>, Condvar)) {
    let (lock, cvar) = status_gen;
    if let Ok(mut g) = lock.lock() {
        *g = g.wrapping_add(1);
        cvar.notify_all();
    }
}

pub(crate) async fn run_http_listener_loop(
    initial_host: String,
    initial_port: u16,
    state: AppState,
    active_bind: Arc<RwLock<(String, u16)>>,
    server_status: Arc<RwLock<ServerStatus>>,
    status_gen: Arc<(Mutex<u64>, Condvar)>,
    mut cmd_rx: tokio::sync::mpsc::UnboundedReceiver<HttpCommand>,
    cancel: CancellationToken,
) {
    let mut target_host = initial_host;
    let mut target_port = initial_port;

    loop {
        if cancel.is_cancelled() {
            break;
        }

        let addr = config::format_bind_address(&target_host, target_port);
        let listener = match tokio::net::TcpListener::bind(&addr).await {
            Ok(l) => l,
            Err(err) => {
                set_server_status(
                    &server_status,
                    ServerStatus::BindFailed {
                        address: addr.clone(),
                        error: err.to_string(),
                    },
                );
                notify_status_gen(&status_gen);
                tracing::error!(address = %addr, error = %err, "Failed to bind HTTP server");

                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break,
                    cmd = cmd_rx.recv() => {
                        match cmd {
                            Some(HttpCommand::Rebind { mut host, mut port }) => {
                                while let Ok(HttpCommand::Rebind { host: next_h, port: next_p }) = cmd_rx.try_recv() {
                                    host = next_h;
                                    port = next_p;
                                }
                                target_host = host;
                                target_port = port;
                                continue;
                            }
                            None => break,
                        }
                    }
                }
            }
        };

        let local_addr = listener.local_addr().ok();
        let bound_port = local_addr.map(|a| a.port()).unwrap_or(target_port);
        let bound_addr = local_addr
            .map(|a| a.to_string())
            .unwrap_or_else(|| addr.clone());

        if let Ok(mut guard) = active_bind.write() {
            *guard = (target_host.clone(), bound_port);
        }
        set_server_status(&server_status, ServerStatus::Listening(bound_addr.clone()));
        notify_status_gen(&status_gen);
        tracing::info!(address = %bound_addr, "obs-now-playing-api HTTP server listening");

        let listener_cancel = cancel.child_token();
        let router = build_router(state.with_shutdown(listener_cancel.clone()));
        let shutdown_signal = listener_cancel.clone().cancelled_owned();
        let mut server_task = tokio::spawn(async move {
            if let Err(err) = axum::serve(listener, router)
                .with_graceful_shutdown(shutdown_signal)
                .await
            {
                tracing::error!(error = %err, "HTTP server exited with error");
            }
        });

        let mut next_rebind: Option<(String, u16)> = None;
        let mut should_exit = false;

        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                should_exit = true;
            }
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(HttpCommand::Rebind { mut host, mut port }) => {
                        while let Ok(HttpCommand::Rebind { host: next_h, port: next_p }) = cmd_rx.try_recv() {
                            host = next_h;
                            port = next_p;
                        }
                        if host == target_host && port == target_port && port != 0 {
                            notify_status_gen(&status_gen);
                            // Keep serving on the existing listener.
                            tokio::select! {
                                biased;
                                _ = cancel.cancelled() => {
                                    should_exit = true;
                                }
                                cmd2 = cmd_rx.recv() => {
                                    match cmd2 {
                                        Some(HttpCommand::Rebind { mut host, mut port }) => {
                                            while let Ok(HttpCommand::Rebind { host: next_h, port: next_p }) = cmd_rx.try_recv() {
                                                host = next_h;
                                                port = next_p;
                                            }
                                            next_rebind = Some((host, port));
                                        }
                                        None => {
                                            should_exit = true;
                                        }
                                    }
                                }
                                _ = &mut server_task => {}
                            }
                        } else {
                            next_rebind = Some((host, port));
                        }
                    }
                    None => {
                        should_exit = true;
                    }
                }
            }
            _ = &mut server_task => {}
        }

        listener_cancel.cancel();
        if !server_task.is_finished() {
            if tokio::time::timeout(REBIND_GRACE_TIMEOUT, &mut server_task)
                .await
                .is_err()
            {
                server_task.abort();
                let _ = server_task.await;
            }
        }

        if should_exit {
            break;
        }
        if let Some((host, port)) = next_rebind {
            target_host = host;
            target_port = port;
        }
    }
}

fn run_http_server(
    host: String,
    port: u16,
    state: AppState,
    active_bind: Arc<RwLock<(String, u16)>>,
    server_status: Arc<RwLock<ServerStatus>>,
    status_gen: Arc<(Mutex<u64>, Condvar)>,
    cmd_rx: tokio::sync::mpsc::UnboundedReceiver<HttpCommand>,
    cancel: CancellationToken,
    _done: CompletionSignal,
) {
    let addr = config::format_bind_address(&host, port);
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            set_server_status(
                &server_status,
                ServerStatus::BindFailed {
                    address: addr,
                    error: err.to_string(),
                },
            );
            notify_status_gen(&status_gen);
            tracing::error!(error = %err, "Failed to build Tokio runtime for HTTP server");
            return;
        }
    };

    runtime.block_on(run_http_listener_loop(
        host,
        port,
        state,
        active_bind,
        server_status,
        status_gen,
        cmd_rx,
        cancel,
    ));
}

fn start_plugin() -> bool {
    init_tracing();

    let lock = SERVER_HANDLE.get_or_init(|| Mutex::new(None));
    let mut guard = match lock.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };

    if guard.is_some() {
        return true;
    }

    let initial_config = Config::load();
    let update_interval_ms = initial_config.update_interval_ms();
    let initial_host = initial_config.host.clone();
    let initial_port = initial_config.port;

    let config_lock = Arc::new(RwLock::new(initial_config));
    let active_bind = Arc::new(RwLock::new((initial_host.clone(), initial_port)));
    let detected_players = Arc::new(RwLock::new(Vec::new()));
    let history = Arc::new(RwLock::new(TrackHistory::new()));
    let (events_tx, _) = tokio::sync::broadcast::channel(server::EVENTS_CHANNEL_CAPACITY);
    let server_status = Arc::new(RwLock::new(ServerStatus::Starting));
    let poll_gen = Arc::new((Mutex::new(0u64), Condvar::new()));
    let status_gen = Arc::new((Mutex::new(0u64), Condvar::new()));

    let cancel = CancellationToken::new();
    let state = AppState {
        track: Arc::new(RwLock::new(TrackInfo::stopped(update_interval_ms))),
        art_cache: Arc::new(ArtworkCache::new()),
        detected_players: detected_players.clone(),
        history,
        events_tx,
        shutdown: cancel.clone(),
    };

    let (wake_tx, wake_rx) = mpsc::channel::<MonitorCommand>();
    let (http_cmd_tx, http_cmd_rx) = tokio::sync::mpsc::unbounded_channel::<HttpCommand>();
    let (monitor_done_tx, monitor_done_rx) = mpsc::sync_channel::<()>(1);
    let (http_done_tx, http_done_rx) = mpsc::sync_channel::<()>(1);

    let monitor_cfg = config_lock.clone();
    let monitor_gen = poll_gen.clone();
    let monitor_state = state.clone();
    let monitor_cancel = cancel.clone();
    let monitor_thread = match thread::Builder::new()
        .name("obs-now-playing-monitor".to_string())
        .spawn(move || {
            run_monitor_loop(
                monitor_cfg,
                monitor_gen,
                monitor_state,
                monitor_cancel,
                wake_rx,
                CompletionSignal(monitor_done_tx),
            );
        }) {
        Ok(handle) => Some(handle),
        Err(err) => {
            tracing::error!(error = %err, "Failed to spawn media monitor thread");
            None
        }
    };

    let http_host = initial_host.clone();
    let http_port = initial_port;
    let http_active_bind = active_bind.clone();
    let http_status = server_status.clone();
    let http_status_gen = status_gen.clone();
    let http_cancel = cancel.clone();
    let http_thread = match thread::Builder::new()
        .name("obs-now-playing-http".to_string())
        .spawn(move || {
            run_http_server(
                http_host,
                http_port,
                state,
                http_active_bind,
                http_status,
                http_status_gen,
                http_cmd_rx,
                http_cancel,
                CompletionSignal(http_done_tx),
            );
        }) {
        Ok(handle) => Some(handle),
        Err(err) => {
            set_server_status(
                &server_status,
                ServerStatus::BindFailed {
                    address: config::format_bind_address(&initial_host, initial_port),
                    error: err.to_string(),
                },
            );
            tracing::error!(error = %err, "Failed to spawn HTTP server thread");
            None
        }
    };

    let refresh_tx = wake_tx.clone();
    let refresh_gen = poll_gen.clone();
    let refresh_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let (lock, cvar) = &*refresh_gen;
        let start_gen = lock.lock().map(|g| *g).unwrap_or(0);
        if refresh_tx.send(MonitorCommand::Refresh).is_err() {
            return;
        }
        if let Ok(mut g) = lock.lock() {
            let deadline = Instant::now() + REFRESH_WAIT_TIMEOUT;
            while *g == start_gen {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let Ok((next_g, timeout_res)) = cvar.wait_timeout(g, remaining) else {
                    break;
                };
                g = next_g;
                if timeout_res.timed_out() {
                    break;
                }
            }
        }
    });

    let changed_tx = wake_tx.clone();
    let config_changed_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let _ = changed_tx.send(MonitorCommand::Refresh);
    });

    let rebind_cmd_tx = http_cmd_tx.clone();
    let rebind_status_gen = status_gen;
    let rebind_fn: Arc<dyn Fn(String, u16) + Send + Sync> = Arc::new(move |host, port| {
        let (lock, cvar) = &*rebind_status_gen;
        let start_gen = lock.lock().map(|g| *g).unwrap_or(0);
        if rebind_cmd_tx.send(HttpCommand::Rebind { host, port }).is_err() {
            return;
        }
        if let Ok(mut g) = lock.lock() {
            let deadline = Instant::now() + REBIND_WAIT_TIMEOUT;
            while *g == start_gen {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let Ok((next_g, timeout_res)) = cvar.wait_timeout(g, remaining) else {
                    break;
                };
                g = next_g;
                if timeout_res.timed_out() {
                    break;
                }
            }
        }
    });

    let ui_ctx = Arc::new(UiSharedContext {
        config: config_lock,
        detected_players,
        active_bind,
        server_status,
        action_status: Arc::new(RwLock::new(ActionStatus::default())),
        refresh_fn,
        config_changed_fn,
        rebind_fn,
    });
    let ui_handle = obs_ui::init(ui_ctx);

    *guard = Some(ServerHandle {
        cancel,
        wake_tx: Some(wake_tx),
        http_cmd_tx: Some(http_cmd_tx),
        monitor_done_rx,
        http_done_rx,
        monitor_thread,
        http_thread,
        ui_handle,
    });

    true
}

fn stop_plugin() {
    let Some(lock) = SERVER_HANDLE.get() else {
        return;
    };

    let handle_opt = match lock.lock() {
        Ok(mut guard) => guard.take(),
        Err(poisoned) => poisoned.into_inner().take(),
    };

    let Some(mut handle) = handle_opt else {
        return;
    };

    if let Some(ui) = handle.ui_handle.take() {
        ui.release();
    }

    handle.cancel.cancel();
    handle.http_cmd_tx.take();
    if let Some(wake_tx) = handle.wake_tx.take() {
        let _ = wake_tx.send(MonitorCommand::Shutdown);
        drop(wake_tx);
    }

    if handle.http_thread.is_some() {
        match handle.http_done_rx.recv_timeout(SHUTDOWN_WAIT_TIMEOUT) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(t) = handle.http_thread.take() {
                    let _ = t.join();
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                tracing::warn!("Timed out waiting for HTTP server thread to stop");
            }
        }
    }

    if handle.monitor_thread.is_some() {
        match handle.monitor_done_rx.recv_timeout(SHUTDOWN_WAIT_TIMEOUT) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(t) = handle.monitor_thread.take() {
                    let _ = t.join();
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                tracing::warn!("Timed out waiting for media monitor thread to stop");
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn obs_module_set_pointer(module: *mut c_void) {
    OBS_MODULE_POINTER.store(module, Ordering::Release);
}

#[no_mangle]
pub extern "C" fn obs_current_module() -> *mut c_void {
    OBS_MODULE_POINTER.load(Ordering::Acquire)
}

#[no_mangle]
pub extern "C" fn obs_module_ver() -> u32 {
    LIBOBS_API_VER
}

#[no_mangle]
pub extern "C" fn obs_module_name() -> *const c_char {
    MODULE_NAME.as_ptr() as *const c_char
}

#[no_mangle]
pub extern "C" fn obs_module_description() -> *const c_char {
    MODULE_DESCRIPTION.as_ptr() as *const c_char
}

#[no_mangle]
pub extern "C" fn obs_module_author() -> *const c_char {
    MODULE_AUTHOR.as_ptr() as *const c_char
}

#[no_mangle]
pub extern "C" fn obs_module_load() -> bool {
    panic::catch_unwind(AssertUnwindSafe(start_plugin)).unwrap_or(false)
}

#[no_mangle]
pub extern "C" fn obs_module_unload() {
    let _ = panic::catch_unwind(AssertUnwindSafe(stop_plugin));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};

    async fn wait_for_gen_change(status_gen: Arc<(Mutex<u64>, Condvar)>, prev_gen: u64) -> u64 {
        tokio::task::spawn_blocking(move || {
            let (lock, cvar) = &*status_gen;
            let mut g = lock.lock().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while *g == prev_gen {
                let remaining = deadline.saturating_duration_since(Instant::now());
                assert!(!remaining.is_zero(), "timed out waiting for status_gen");
                let (next_g, _) = cvar.wait_timeout(g, remaining).unwrap();
                g = next_g;
            }
            *g
        })
        .await
        .unwrap()
    }

    #[test]
    fn should_broadcast_track_detects_playing_metadata_and_seek_changes() {
        let stopped = TrackInfo::stopped(1000);
        assert!(!should_broadcast_track(&stopped, &stopped));

        let playing = TrackInfo {
            status: "Playing".into(),
            title: "Song".into(),
            artist: "Artist".into(),
            ..TrackInfo::stopped(1000)
        };
        assert!(should_broadcast_track(&stopped, &playing));
        assert!(should_broadcast_track(&playing, &playing));

        let paused = TrackInfo {
            status: "Paused".into(),
            position: 10.0,
            ..playing.clone()
        };
        assert!(should_broadcast_track(&playing, &paused));
        assert!(!should_broadcast_track(&paused, &paused));

        let paused_small_delta = TrackInfo {
            position: 10.2,
            ..paused.clone()
        };
        assert!(!should_broadcast_track(&paused, &paused_small_delta));

        let paused_seek = TrackInfo {
            position: 15.0,
            ..paused.clone()
        };
        assert!(should_broadcast_track(&paused, &paused_seek));
    }

    #[tokio::test]
    async fn live_http_rebind_switches_ports_and_recovers_from_bind_failure() {
        let cancel = CancellationToken::new();
        let (events_tx, _) = tokio::sync::broadcast::channel(server::EVENTS_CHANNEL_CAPACITY);
        let state = AppState {
            track: Arc::new(RwLock::new(TrackInfo::stopped(1000))),
            art_cache: Arc::new(ArtworkCache::new()),
            detected_players: Arc::new(RwLock::new(Vec::new())),
            history: Arc::new(RwLock::new(TrackHistory::new())),
            events_tx,
            shutdown: cancel.clone(),
        };
        let active_bind = Arc::new(RwLock::new(("127.0.0.1".to_string(), 0u16)));
        let server_status = Arc::new(RwLock::new(ServerStatus::Starting));
        let status_gen = Arc::new((Mutex::new(0u64), Condvar::new()));
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();

        let task = tokio::spawn(run_http_listener_loop(
            "127.0.0.1".to_string(),
            0,
            state,
            active_bind.clone(),
            server_status.clone(),
            status_gen.clone(),
            cmd_rx,
            cancel.clone(),
        ));

        let mut gen = wait_for_gen_change(status_gen.clone(), 0).await;
        let first_port = active_bind.read().unwrap().1;
        assert_ne!(first_port, 0);
        assert!(matches!(
            *server_status.read().unwrap(),
            ServerStatus::Listening(_)
        ));

        // Verify first port responds
        let mut buf = tokio::task::spawn_blocking(move || {
            let mut conn = std::net::TcpStream::connect(("127.0.0.1", first_port)).unwrap();
            conn.write_all(
                b"GET /api/now-playing HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
            let mut buf = String::new();
            conn.read_to_string(&mut buf).unwrap();
            buf
        })
        .await
        .unwrap();
        assert!(buf.contains("200 OK"));
        buf.clear();

        // Rebind to another ephemeral port
        cmd_tx
            .send(HttpCommand::Rebind {
                host: "127.0.0.1".to_string(),
                port: 0,
            })
            .unwrap();
        gen = wait_for_gen_change(status_gen.clone(), gen).await;
        let second_port = active_bind.read().unwrap().1;
        assert_ne!(second_port, 0);

        let buf2 = tokio::task::spawn_blocking(move || {
            let mut conn2 = std::net::TcpStream::connect(("127.0.0.1", second_port)).unwrap();
            conn2
                .write_all(
                    b"GET /api/players HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            let mut buf2 = String::new();
            conn2.read_to_string(&mut buf2).unwrap();
            buf2
        })
        .await
        .unwrap();
        assert!(buf2.contains("200 OK"));
        let _ = buf;

        // Occupy a port to force BindFailed, verify loop stays alive and recovers
        let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let conflict_port = occupied.local_addr().unwrap().port();

        cmd_tx
            .send(HttpCommand::Rebind {
                host: "127.0.0.1".to_string(),
                port: conflict_port,
            })
            .unwrap();
        gen = wait_for_gen_change(status_gen.clone(), gen).await;
        assert!(matches!(
            *server_status.read().unwrap(),
            ServerStatus::BindFailed { .. }
        ));

        drop(occupied);
        cmd_tx
            .send(HttpCommand::Rebind {
                host: "127.0.0.1".to_string(),
                port: 0,
            })
            .unwrap();
        let _ = wait_for_gen_change(status_gen.clone(), gen).await;
        assert!(matches!(
            *server_status.read().unwrap(),
            ServerStatus::Listening(_)
        ));

        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("listener loop did not stop")
            .unwrap();
    }
}
