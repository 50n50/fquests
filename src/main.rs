#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod cli;
mod dummy_window;
mod gui;
mod models;
mod rpc;
mod runner;

use std::path::PathBuf;

fn main() {
    // 1. Check immediately if this process is a cloned Quest dummy game instance.
    // Driven purely via environment variables so process argv stays 100% authentic for Discord!
    if dummy_window::is_dummy_mode() {
        dummy_window::run_dummy_game_window();
        return;
    }

    // 2. Sweep any leftover temp sandbox directories from prior sessions.
    runner::cleanup_stale_sandboxes();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cli_mode = false;
    let mut force_refresh = false;
    let mut update_only = false;
    let mut show_help = false;
    let mut show_version = false;
    let mut custom_json: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--cli" | "-c" => cli_mode = true,
            "--refresh" | "-r" => force_refresh = true,
            "--update-json" | "--update" => update_only = true,
            "--help" | "-h" => show_help = true,
            "--version" | "-V" => show_version = true,
            "--json" | "-j" if i + 1 < args.len() => {
                custom_json = Some(PathBuf::from(&args[i + 1]));
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }

    if cli_mode || update_only || show_help || show_version {
        attach_parent_console(cli_mode);
    }

    if show_version {
        println!("fquests {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    if show_help {
        println!("FQuests v{} — Native Discord Quest Solver", env!("CARGO_PKG_VERSION"));
        println!("\nUSAGE:");
        println!("  fquests [OPTIONS]");
        println!("\nOPTIONS:");
        println!("  -c, --cli            Run interactive terminal CLI mode");
        println!("  -r, --refresh        Force refresh detectable_apps.json on startup");
        println!("      --update-json    Fetch latest detectable_apps.json from Discord API and exit");
        println!("  -j, --json <PATH>    Use a custom detectable_apps.json file path");
        println!("  -V, --version        Print version information");
        println!("  -h, --help           Print this help message");
        return;
    }

    if update_only {
        let target = custom_json.unwrap_or_else(api::resolve_default_cache_path);
        println!("Updating Discord detectable apps database -> {:?}...", target);
        match api::fetch_and_save_apps(&target) {
            Ok((_apps, meta)) => {
                println!(
                    "Successfully updated {:?}: {} total apps ({} Windows games).",
                    meta.path, meta.total_apps, meta.windows_apps
                );
            }
            Err(e) => {
                eprintln!("Failed to update JSON: {}", e);
                std::process::exit(1);
            }
        }
        return;
    }

    if cli_mode {
        cli::run_cli_interactive(custom_json.as_deref(), force_refresh);
    } else if let Err(e) = gui::launch_gui(force_refresh) {
        attach_parent_console(false);
        eprintln!("FQuests GUI error: {}", e);
        std::process::exit(1);
    }
}

fn attach_parent_console(alloc_if_missing: bool) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{
            AllocConsole, AttachConsole, ATTACH_PARENT_PROCESS,
        };
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 && alloc_if_missing {
            let _ = AllocConsole();
        }
    }
    #[cfg(not(windows))]
    let _ = alloc_if_missing;
}
