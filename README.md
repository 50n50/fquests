# FQuests

Fast, zero-dependency native **Rust** desktop & CLI utility for completing **Discord Play & Stream Quests** on Windows.

FQuests fetches Discord's detectable applications catalog (`detectable_apps.json`), stages an authentic native Win32 game process inside an isolated `%TEMP%` sandbox matching Discord's exact path, non-launcher binary, and command-line rules, renders a live 20 FPS Windows Graphics Capture (WGC) frame surface, and cleans everything up automatically when finished.

---

## Highlights & Detection Improvements (v2.0 Rust Rewrite)

- **100% Self-Contained Native Rust Binary** — No Python, no `.NET` `csc.exe` runtime compilation, and zero external DLLs. Uses Windows native `schannel` TLS and OpenGL/`egui` into a single portable `.exe`.
- **Smart Launcher Exclusion (`is_launcher: false` Priority)** — Automatically ranks genuine shipping binaries ahead of launcher executables (`is_launcher: true`, e.g., *Dead by Daylight*), preventing quests from stalling in a launcher state.
- **Authentic Process Command-Line & `arguments` Support** — Cloned game instances enter window mode via environment variables rather than extra CLI flags, keeping `GetCommandLineW` 100% clean while passing Discord's required game arguments verbatim (e.g., `-game garrysmod`, `-game tf` for Source/Java titles).
- **Exact Boundary (`>`) & NTFS Path Sanitization** — Properly handles Discord's `>` exact-filename prefix (`>hl2.exe`, `>javaw.exe`) and sanitizes malformed catalog paths instead of failing on Windows NTFS creation.
- **Isolated `%TEMP%` Sandbox & Crash Sweep** — Never pollutes your working folder; stages nested relative paths (e.g., `_retail_\wow-64.exe`) inside `%TEMP%\fquests_sandbox` and sweeps stale folders on startup and exit.
- **20 FPS WGC Stream Surface (`STREAM_ON_DESKTOP` Ready)** — Double-buffered Win32 GDI surface continuously emits pixel deltas at ~0% CPU so Discord **Go Live** screen sharing never stalls waiting for frames, with a **Background Window (No Focus Steal)** option.
- **+1m Heartbeat Safety Buffer** — Discord Quest heartbeats (`POST /quests/{id}/heartbeat`) fire roughly every 30–60 seconds; the optional `+60s` buffer prevents quests from cutting off at 95–99%.
- **Live Discord IPC Status & Optional RPC Bridge** — Non-intrusively monitors `\\.\pipe\discord-ipc-0..9` to show live Discord Desktop status and optionally announces `SET_ACTIVITY` with the game's `Application ID` and spawned `PID` (enabling SDK/RPC-only entries that have no `.exe` definitions).
- **One-Click JSON Database Updater** — Built-in **↻ Update JSON** button (and `--update-json` CLI command) atomically downloads and validates the latest `detectable_apps.json` from Discord's API, or lets you load a custom JSON file.

---

## Usage

### GUI Mode (Default)
Download `fquests-windows-x86_64.exe` from [**Releases**](../../releases) (or build from source) and run it:

```powershell
.\fquests.exe
```

- Use **↻ Update JSON** in the top header at any time to pull newly added Quest games from Discord's API.
- Search by **game title**, **executable name**, or **Application ID**.
- Toggle **Windows `.exe` only** off if you need to target an SDK/RPC-only game entry.

### CLI Mode
```powershell
# Interactive terminal mode
.\fquests.exe --cli

# Force refresh detectable_apps.json on startup
.\fquests.exe --refresh

# Headless one-shot JSON update from Discord API and exit
.\fquests.exe --update-json

# Load a custom detectable_apps.json file
.\fquests.exe --json path\to\detectable_apps.json
```

---

## Building from Source

Requires Rust (`stable-x86_64-pc-windows-msvc` recommended on Windows):

```powershell
cargo test
cargo build --release
```

The optimized standalone binary will be created at `target/release/fquests.exe`.

---

## GitHub Actions CI & Releases

- **CI (`.github/workflows/ci.yml`)**: Runs unit tests, `cargo clippy -D warnings`, and builds `fquests.exe` on every push and pull request to `main`.
- **Releases (`.github/workflows/release.yml`)**: Pushing any `v*` tag (e.g., `git tag v2.0.0 && git push origin v2.0.0`) or triggering the workflow manually via `workflow_dispatch` builds `fquests-windows-x86_64.exe`, packages a portable `.zip`, generates `SHA256SUMS.txt`, and publishes a GitHub Release automatically.

---

## Quest Tips & Troubleshooting

1. **Accept the Quest First**: Open `Discord > User Settings > Gift Inventory / Quests` and click **Accept Quest** before starting.
2. **Play vs. Stream Quests**:
   - **Play Quests**: Keep the spawned game window open until the timer completes (`Background Window` keeps it behind your active apps without stealing focus).
   - **Stream Quests**: Join a Discord Voice Channel with at least one friend watching, click **Share Screen**, and select the spawned game window. **Do not minimize** the game window while streaming so Windows Graphics Capture continues receiving frames.
3. **Privacy Setting**: Ensure `Discord > User Settings > Data & Privacy > In-game Rewards (aka Quests)` is toggled **ON**.
4. **Client Reload**: If Discord doesn't register the game within 30 seconds, press `Ctrl + R` in Discord while the game window is running.
