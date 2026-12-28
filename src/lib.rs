pub mod config;
pub mod media;
pub mod obs_ui;
pub mod server;

use config::Config;
use media::{ArtworkCache, DetectedPlayer, TrackInfo};
use obs_ui::{ObsUiHandle, UiSharedContext};
use server::{build_router, AppState};
use std::ffi::{c_char, c_void};
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

include!(concat!(env!("OUT_DIR"), "/obs_ver.rs"));

const MODULE_NAME: &[u8] = b"Now Playing API\0";
const MODULE_DESCRIPTION: &[u8] =
    b"Cross-platform, player-agnostic HTTP API exposing current track metadata and album art.\0";
const MODULE_AUTHOR: &[u8] = b"obs-now-playing-api contributors\0";

const SHUTDOWN_WAIT_TIMEOUT: Duration = Duration::from_secs(2);
const REFRESH_WAIT_TIMEOUT: Duration = Duration::from_millis(300);

static OBS_MODULE_POINTER: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static SERVER_HANDLE: OnceLock<Mutex<Option<ServerHandle>>> = OnceLock::new();

enum MonitorCommand {
    Refresh,
    Shutdown,
}

struct ServerHandle {
    cancel: CancellationToken,
    wake_tx: Option<mpsc::Sender<MonitorCommand>>,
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

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("obs_now_playing_api=info"));

    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

fn run_monitor_loop(
    config_lock: Arc<RwLock<Config>>,
    detected_players: Arc<RwLock<Vec<DetectedPlayer>>>,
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
        if let Ok(mut guard) = state.track.write() {
            *guard = result.track;
        }
        if let Ok(mut guard) = detected_players.write() {
            *guard = result.players;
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

fn run_http_server(
    host: String,
    port: u16,
    state: AppState,
    cancel: CancellationToken,
    _done: CompletionSignal,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            tracing::error!(error = %err, "Failed to build Tokio runtime for HTTP server");
            return;
        }
    };

    runtime.block_on(async move {
        let addr = format!("{host}:{port}");
        let listener = match tokio::net::TcpListener::bind(&addr).await {
            Ok(l) => l,
            Err(err) => {
                tracing::error!(address = %addr, error = %err, "Failed to bind HTTP server");
                return;
            }
        };

        tracing::info!(address = %addr, "obs-now-playing-api HTTP server listening");

        let router = build_router(state);
        let shutdown = cancel.cancelled_owned();
        if let Err(err) = axum::serve(listener, router)
            .with_graceful_shutdown(shutdown)
            .await
        {
            tracing::error!(error = %err, "HTTP server exited with error");
        }
    });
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
    let active_bind = (initial_config.host.clone(), initial_config.port);

    let config_lock = Arc::new(RwLock::new(initial_config));
    let detected_players = Arc::new(RwLock::new(Vec::new()));
    let poll_gen = Arc::new((Mutex::new(0u64), Condvar::new()));

    let state = AppState {
        track: Arc::new(RwLock::new(TrackInfo::stopped(update_interval_ms))),
        art_cache: Arc::new(ArtworkCache::new()),
    };

    let cancel = CancellationToken::new();
    let (wake_tx, wake_rx) = mpsc::channel::<MonitorCommand>();
    let (monitor_done_tx, monitor_done_rx) = mpsc::sync_channel::<()>(1);
    let (http_done_tx, http_done_rx) = mpsc::sync_channel::<()>(1);

    let monitor_cfg = config_lock.clone();
    let monitor_players = detected_players.clone();
    let monitor_gen = poll_gen.clone();
    let monitor_state = state.clone();
    let monitor_cancel = cancel.clone();
    let monitor_thread = match thread::Builder::new()
        .name("obs-now-playing-monitor".to_string())
        .spawn(move || {
            run_monitor_loop(
                monitor_cfg,
                monitor_players,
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

    let http_host = active_bind.0.clone();
    let http_port = active_bind.1;
    let http_cancel = cancel.clone();
    let http_thread = match thread::Builder::new()
        .name("obs-now-playing-http".to_string())
        .spawn(move || {
            run_http_server(
                http_host,
                http_port,
                state,
                http_cancel,
                CompletionSignal(http_done_tx),
            );
        }) {
        Ok(handle) => Some(handle),
        Err(err) => {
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

    let ui_ctx = Arc::new(UiSharedContext {
        config: config_lock,
        detected_players,
        active_bind,
        refresh_fn,
        config_changed_fn,
    });
    let ui_handle = obs_ui::init(ui_ctx);

    *guard = Some(ServerHandle {
        cancel,
        wake_tx: Some(wake_tx),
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
