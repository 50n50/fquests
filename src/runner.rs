use crate::dummy_window::{
    ENV_APP_ID, ENV_DUMMY_MODE, ENV_GAME_TITLE, ENV_NO_ACTIVATE, ENV_TARGET_SECS,
};
use crate::models::{ sanitize_rel_win_path, split_cli_args, DetectableApp, NormalizedExecutable};
use crate::rpc::DiscordRpcSession;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct RunnerConfig {
    pub app: DetectableApp,
    pub executable: Option<NormalizedExecutable>,
    pub target_duration_secs: u64,
    pub heartbeat_buffer_secs: u64,
    pub background_no_activate: bool,
    pub enable_rpc_bridge: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestState {
    Running,
    Completed,
    Cancelled,
    ProcessExitedEarly,
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct RunnerSnapshot {
    pub app_name: String,
    pub app_id: String,
    pub target_exe_path: PathBuf,
    pub pid: Option<u32>,
    pub elapsed_secs: u64,
    pub total_duration_secs: u64,
    pub rpc_active: bool,
    pub state: QuestState,
    pub logs: Vec<String>,
}

pub struct QuestRunnerHandle {
    cancel_flag: Arc<AtomicBool>,
    snapshot: Arc<Mutex<RunnerSnapshot>>,
}

impl QuestRunnerHandle {
    pub fn snapshot(&self) -> RunnerSnapshot {
        self.snapshot.lock().unwrap().clone()
    }

    pub fn take_new_logs(&self) -> Vec<String> {
        let mut guard = self.snapshot.lock().unwrap();
        std::mem::take(&mut guard.logs)
    }

    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
    }

    pub fn is_active(&self) -> bool {
        matches!(self.snapshot.lock().unwrap().state, QuestState::Running)
    }
}

fn sandbox_root_dir() -> PathBuf {
    std::env::temp_dir().join("fquests_sandbox")
}

/// Sweeps leftover temporary sandbox directories from any prior crashed sessions.
pub fn cleanup_stale_sandboxes() {
    let root = sandbox_root_dir();
    if !root.exists() {
        return;
    }
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                // Best-effort removal; if a binary inside is actively running, Windows locks it automatically
                let _ = fs::remove_dir_all(&path);
            }
        }
    }
}

pub fn start_quest_runner(cfg: RunnerConfig) -> Result<QuestRunnerHandle, String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Failed to locate FQuests executable: {}", e))?;

    let total_secs = cfg
        .target_duration_secs
        .saturating_add(cfg.heartbeat_buffer_secs)
        .max(1);

    let (rel_path, cli_args, is_fallback_exe) = match &cfg.executable {
        Some(ex) => (
            ex.clean_rel_path.clone(),
            ex.arguments
                .as_deref()
                .map(split_cli_args)
                .unwrap_or_default(),
            false,
        ),
        None => {
            let fallback_name = sanitize_rel_win_path(&format!(
                "{}.exe",
                cfg.app
                    .name
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .collect::<String>()
                    .to_lowercase()
            ));
            let name = if fallback_name.is_empty() {
                "quest_game.exe".to_string()
            } else {
                fallback_name
            };
            (name, Vec::new(), true)
        }
    };

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let session_dir = sandbox_root_dir().join(format!("run_{}_{}", std::process::id(), ts));
    let target_exe_path = session_dir.join(&rel_path);

    let exe_parent = target_exe_path
        .parent()
        .ok_or_else(|| "Invalid target executable path".to_string())?;
    fs::create_dir_all(exe_parent)
        .map_err(|e| format!("Failed to create sandbox folder {:?}: {}", exe_parent, e))?;

    fs::copy(&current_exe, &target_exe_path).map_err(|e| {
        let _ = fs::remove_dir_all(&session_dir);
        format!("Failed to stage game binary at {:?}: {}", target_exe_path, e)
    })?;

    let mut cmd = Command::new(&target_exe_path);
    cmd.current_dir(exe_parent)
        .args(&cli_args)
        .env(ENV_DUMMY_MODE, "1")
        .env(ENV_GAME_TITLE, &cfg.app.name)
        .env(ENV_APP_ID, &cfg.app.id)
        .env(ENV_TARGET_SECS, total_secs.to_string())
        .env(
            ENV_NO_ACTIVATE,
            if cfg.background_no_activate { "1" } else { "0" },
        );

    let mut child: Child = cmd.spawn().map_err(|e| {
        let _ = fs::remove_dir_all(&session_dir);
        format!("Failed to launch target executable: {}", e)
    })?;

    let pid = child.id();
    let mut init_logs = Vec::new();
    init_logs.push(format!(
        "Spawned native process '{}' (PID {})",
        rel_path.replace('\\', "/"),
        pid
    ));
    if !cli_args.is_empty() {
        init_logs.push(format!("Applied authentic process arguments: {}", cli_args.join(" ")));
    }
    if cfg.heartbeat_buffer_secs > 0 {
        init_logs.push(format!(
            "Added +{}s heartbeat safety buffer (total runtime: {}m {:02}s)",
            cfg.heartbeat_buffer_secs,
            total_secs / 60,
            total_secs % 60
        ));
    }

    let should_use_rpc = cfg.enable_rpc_bridge || is_fallback_exe;
    let mut rpc_session: Option<DiscordRpcSession> = None;
    if should_use_rpc && !cfg.app.id.is_empty() {
        match DiscordRpcSession::connect_and_announce(&cfg.app.id, pid, "In Game") {
            Ok(sess) => {
                init_logs.push(format!(
                    "Connected Discord RPC IPC bridge for App ID {}",
                    cfg.app.id
                ));
                rpc_session = Some(sess);
            }
            Err(err) => {
                init_logs.push(format!("RPC IPC note: {} (continuing with process detection)", err));
            }
        }
    }

    let rpc_active = rpc_session.is_some();
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let snapshot = Arc::new(Mutex::new(RunnerSnapshot {
        app_name: cfg.app.name.clone(),
        app_id: cfg.app.id.clone(),
        target_exe_path: target_exe_path.clone(),
        pid: Some(pid),
        elapsed_secs: 0,
        total_duration_secs: total_secs,
        rpc_active,
        state: QuestState::Running,
        logs: init_logs,
    }));

    let cancel_clone = Arc::clone(&cancel_flag);
    let snap_clone = Arc::clone(&snapshot);
    let app_name = cfg.app.name.clone();

    thread::spawn(move || {
        let start_instant = Instant::now();
        let _keep_rpc_alive = rpc_session;

        loop {
            if cancel_clone.load(Ordering::SeqCst) {
                cleanup_child_and_dir(&mut child, &session_dir);
                let mut g = snap_clone.lock().unwrap();
                g.state = QuestState::Cancelled;
                g.logs.push(format!(
                    "Quest cancelled for '{}'. Process terminated & sandbox cleaned.",
                    app_name
                ));
                break;
            }

            match child.try_wait() {
                Ok(Some(_status)) => {
                    cleanup_dir_with_retry(&session_dir);
                    let mut g = snap_clone.lock().unwrap();
                    g.state = QuestState::ProcessExitedEarly;
                    g.logs.push(format!(
                        "Game window for '{}' was closed externally. Stopped quest timer.",
                        app_name
                    ));
                    break;
                }
                Ok(None) => {}
                Err(e) => {
                    cleanup_child_and_dir(&mut child, &session_dir);
                    let mut g = snap_clone.lock().unwrap();
                    g.state = QuestState::Failed(e.to_string());
                    g.logs.push(format!("Process monitor error: {}", e));
                    break;
                }
            }

            let elapsed = start_instant.elapsed().as_secs();
            {
                let mut g = snap_clone.lock().unwrap();
                g.elapsed_secs = elapsed.min(total_secs);
            }

            if elapsed >= total_secs {
                cleanup_child_and_dir(&mut child, &session_dir);
                {
                    let mut g = snap_clone.lock().unwrap();
                    g.elapsed_secs = total_secs;
                    g.state = QuestState::Completed;
                    g.logs.push(format!(
                        "QUEST COMPLETED for '{}'! Process stopped & temporary files cleaned.",
                        app_name
                    ));
                }
                notify_quest_complete(&app_name, total_secs);
                break;
            }

            thread::sleep(Duration::from_millis(250));
        }
    });

    Ok(QuestRunnerHandle {
        cancel_flag,
        snapshot,
    })
}

fn cleanup_child_and_dir(child: &mut Child, session_dir: &Path) {
    let _ = child.kill();
    let _ = child.wait();
    cleanup_dir_with_retry(session_dir);
}

fn cleanup_dir_with_retry(session_dir: &Path) {
    for _ in 0..8 {
        if !session_dir.exists() || fs::remove_dir_all(session_dir).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(80));
    }
}

fn notify_quest_complete(app_name: &str, total_secs: u64) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
        use windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONASTERISK;
        unsafe {
            MessageBeep(MB_ICONASTERISK);
        }
    }
    let _ = (app_name, total_secs);
}
