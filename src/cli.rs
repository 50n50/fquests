use crate::api::{fetch_and_save_apps, load_or_fetch_apps, search_indexed_apps};
use crate::rpc::is_discord_ipc_available;
use crate::runner::{start_quest_runner, QuestState, RunnerConfig};
use std::io::{self, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

pub fn run_cli_interactive(json_path: Option<&Path>, force_refresh: bool) {
    println!("============================================================");
    println!("          FQUESTS v2.0 — DISCORD QUEST SOLVER (CLI)         ");
    println!("============================================================");

    let discord_live = is_discord_ipc_available();
    println!(
        "Discord Client IPC: {}",
        if discord_live {
            "DETECTED (Online)"
        } else {
            "NOT DETECTED (Ensure Discord Desktop is running)"
        }
    );

    println!("\n[*] Loading Discord detectable games catalog...");
    let (mut apps, mut meta) = match load_or_fetch_apps(json_path, force_refresh) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("[!] Failed to load catalog: {}", e);
            return;
        }
    };

    println!(
        "[+] Loaded {} total apps ({} with Windows executables) from {:?} [Updated: {}]\n",
        meta.total_apps, meta.windows_apps, meta.path, meta.last_modified_display
    );

    loop {
        print!("Search game/exe (or 'u' to update JSON, 'q' to quit) > ");
        let _ = io::stdout().flush();

        let mut query = String::new();
        if io::stdin().read_line(&mut query).is_err() {
            break;
        }
        let q = query.trim();
        if q.is_empty() {
            continue;
        }
        if matches!(q.to_ascii_lowercase().as_str(), "q" | "quit" | "exit") {
            println!("Exiting FQuests.");
            break;
        }
        if matches!(q.to_ascii_lowercase().as_str(), "u" | "update" | "refresh") {
            println!("[*] Fetching latest detectable_apps.json from Discord API...");
            match fetch_and_save_apps(&meta.path) {
                Ok((new_apps, new_meta)) => {
                    let diff = new_meta.total_apps as isize - meta.total_apps as isize;
                    apps = new_apps;
                    meta = new_meta;
                    println!(
                        "[+] JSON updated! {} apps ({:+} change), {} Windows executables.\n",
                        meta.total_apps, diff, meta.windows_apps
                    );
                }
                Err(e) => eprintln!("[!] Update failed: {}\n", e),
            }
            continue;
        }

        let matches = search_indexed_apps(&apps, q, false, 15);
        if matches.is_empty() {
            println!("[!] No games matching '{}' found.\n", q);
            continue;
        }

        println!("\nSelect a game (1-{}):", matches.len());
        for (idx_num, &app_idx) in matches.iter().enumerate() {
            let item = &apps[app_idx];
            let exec_summary = if item.win_execs.is_empty() {
                "RPC Only (No Win32 exe)".to_string()
            } else {
                item.win_execs
                    .iter()
                    .take(3)
                    .map(|e| e.display_label())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            println!(
                "  [{:2}] {} (ID: {}) — {}",
                idx_num + 1,
                item.app.name,
                item.app.id,
                exec_summary
            );
        }
        println!("  [ 0] Back to search");

        print!("\nChoice > ");
        let _ = io::stdout().flush();
        let mut choice_str = String::new();
        if io::stdin().read_line(&mut choice_str).is_err() {
            break;
        }
        let Ok(choice) = choice_str.trim().parse::<usize>() else {
            println!("Invalid number.\n");
            continue;
        };
        if choice == 0 || choice > matches.len() {
            continue;
        }

        let selected = &apps[matches[choice - 1]];
        let mut selected_exec = selected.win_execs.first().cloned();

        if selected.win_execs.len() > 1 {
            println!("\nExecutables for '{}' (non-launchers prioritized):", selected.app.name);
            for (i, ex) in selected.win_execs.iter().enumerate() {
                println!("  [{}] {}", i + 1, ex.display_label());
            }
            print!("Choose executable (1-{}, Enter for 1) > ", selected.win_execs.len());
            let _ = io::stdout().flush();
            let mut ex_in = String::new();
            let _ = io::stdin().read_line(&mut ex_in);
            if let Ok(ex_idx) = ex_in.trim().parse::<usize>() {
                if (1..=selected.win_execs.len()).contains(&ex_idx) {
                    selected_exec = Some(selected.win_execs[ex_idx - 1].clone());
                }
            }
        }

        print!("Duration in minutes (Enter for 15, +1m heartbeat buffer auto-added) > ");
        let _ = io::stdout().flush();
        let mut dur_in = String::new();
        let _ = io::stdin().read_line(&mut dur_in);
        let mins: f64 = dur_in.trim().parse().unwrap_or(15.0);
        let target_secs = ((mins * 60.0).round() as u64).max(1);
        let buffer_secs = if target_secs >= 300 { 60 } else { 0 };

        let cfg = RunnerConfig {
            app: selected.app.clone(),
            executable: selected_exec,
            target_duration_secs: target_secs,
            heartbeat_buffer_secs: buffer_secs,
            background_no_activate: true,
            enable_rpc_bridge: selected.win_execs.is_empty(),
        };

        println!("\n[*] Starting Quest Runner for '{}'...", selected.app.name);
        match start_quest_runner(cfg) {
            Ok(handle) => {
                for line in handle.take_new_logs() {
                    println!("    {}", line);
                }
                while handle.is_active() {
                    let snap = handle.snapshot();
                    let rem = snap.total_duration_secs.saturating_sub(snap.elapsed_secs);
                    let pct = (snap.elapsed_secs as f64 / snap.total_duration_secs as f64) * 100.0;
                    let filled = ((pct / 5.0).floor() as usize).min(20);
                    let bar = format!("{}{}", "█".repeat(filled), "░".repeat(20 - filled));
                    print!(
                        "\r  [{}] {:5.1}% | {:02}:{:02} remaining ",
                        bar,
                        pct,
                        rem / 60,
                        rem % 60
                    );
                    let _ = io::stdout().flush();
                    thread::sleep(Duration::from_millis(500));
                }
                println!();
                for line in handle.take_new_logs() {
                    println!("[+] {}", line);
                }
                let final_state = handle.snapshot().state;
                if final_state == QuestState::Completed {
                    println!("[✓] Quest completed!\n");
                } else {
                    println!("[!] Session ended: {:?}\n", final_state);
                }
            }
            Err(e) => eprintln!("[!] Error starting runner: {}\n", e),
        }
    }
}
