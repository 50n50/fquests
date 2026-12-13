use std::time::Instant;

pub const ENV_DUMMY_MODE: &str = "FQUESTS_DUMMY_MODE";
pub const ENV_GAME_TITLE: &str = "FQUESTS_GAME_TITLE";
pub const ENV_APP_ID: &str = "FQUESTS_APP_ID";
pub const ENV_TARGET_SECS: &str = "FQUESTS_TARGET_SECS";
pub const ENV_NO_ACTIVATE: &str = "FQUESTS_NO_ACTIVATE";

pub fn is_dummy_mode() -> bool {
    std::env::var(ENV_DUMMY_MODE)
        .map(|v| v == "1")
        .unwrap_or(false)
}

pub fn run_dummy_game_window() {
    let title = std::env::var(ENV_GAME_TITLE).unwrap_or_else(|_| "Game Window".to_string());
    let app_id = std::env::var(ENV_APP_ID).unwrap_or_else(|_| "Unknown".to_string());
    let target_secs: u64 = std::env::var(ENV_TARGET_SECS)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(900);
    let no_activate = std::env::var(ENV_NO_ACTIVATE)
        .map(|v| v == "1")
        .unwrap_or(false);

    #[cfg(windows)]
    win32_impl::run_win32_window(&title, &app_id, target_secs, no_activate);

    #[cfg(not(windows))]
    {
        let _ = (&title, &app_id, no_activate);
        let start = Instant::now();
        while start.elapsed().as_secs() < target_secs + 30 {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
}

#[cfg(windows)]
mod win32_impl {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
        DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect, SelectObject,
        SetBkMode, SetTextColor, BitBlt, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
        FW_BOLD, FW_NORMAL, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW, KillTimer,
        LoadCursorW, PostQuitMessage, RegisterClassExW, SetTimer, SetWindowPos, ShowWindow,
        TranslateMessage, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, HWND_BOTTOM, IDC_ARROW, MSG,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOW, SW_SHOWNOACTIVATE, WM_DESTROY,
        WM_ERASEBKGND, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
    };

    struct WindowState {
        title: String,
        app_id: String,
        target_secs: u64,
        start_time: Instant,
    }

    static STATE: OnceLock<WindowState> = OnceLock::new();

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    pub fn run_win32_window(title: &str, app_id: &str, target_secs: u64, no_activate: bool) {
        let _ = STATE.set(WindowState {
            title: title.to_string(),
            app_id: app_id.to_string(),
            target_secs,
            start_time: Instant::now(),
        });

        unsafe {
            let hinstance = GetModuleHandleW(null());
            let class_name = to_wide("FQuestsNativeSurfaceClass");
            let window_title = to_wide(title);

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: null_mut(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: null_mut(),
            };

            RegisterClassExW(&wc);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                window_title.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                960,
                540,
                null_mut(),
                null_mut(),
                hinstance,
                null(),
            );

            if hwnd.is_null() {
                return;
            }

            if no_activate {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                SetWindowPos(
                    hwnd,
                    HWND_BOTTOM,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            } else {
                ShowWindow(hwnd, SW_SHOW);
            }

            // 20 FPS timer (50ms) keeps Windows Graphics Capture (WGC) emitting live video frames
            // for Discord "Go Live" Stream Quests (`STREAM_ON_DESKTOP`) while consuming ~0% CPU.
            SetTimer(hwnd, 1, 50, None);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_ERASEBKGND => 1, // Handled via double-buffered WM_PAINT to prevent flicker
            WM_TIMER => {
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);

                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let width = (rc.right - rc.left).max(1);
                let height = (rc.bottom - rc.top).max(1);

                let mem_dc = CreateCompatibleDC(hdc);
                let mem_bmp = CreateCompatibleBitmap(hdc, width, height);
                let old_bmp = SelectObject(mem_dc, mem_bmp as _);

                // Background fill (#111214)
                let bg_brush = CreateSolidBrush(rgb(17, 18, 20));
                FillRect(mem_dc, &rc, bg_brush);
                DeleteObject(bg_brush as _);

                // Center card (#1E1F24)
                let card_w = (width - 80).clamp(320, 720);
                let card_h = 260;
                let card_left = (width - card_w) / 2;
                let card_top = ((height - card_h) / 2).max(20);
                let card_rc = RECT {
                    left: card_left,
                    top: card_top,
                    right: card_left + card_w,
                    bottom: card_top + card_h,
                };
                let card_brush = CreateSolidBrush(rgb(30, 31, 36));
                FillRect(mem_dc, &card_rc, card_brush);
                DeleteObject(card_brush as _);

                // Top accent stripe on card (#5865F2 Discord Blurple)
                let stripe_rc = RECT {
                    left: card_rc.left,
                    top: card_rc.top,
                    right: card_rc.right,
                    bottom: card_rc.top + 4,
                };
                let accent_brush = CreateSolidBrush(rgb(88, 101, 242));
                FillRect(mem_dc, &stripe_rc, accent_brush);

                if let Some(st) = STATE.get() {
                    let elapsed_ms = st.start_time.elapsed().as_millis() as u64;
                    let elapsed_secs = elapsed_ms / 1000;
                    let rem_secs = st.target_secs.saturating_sub(elapsed_secs);
                    let pct = if st.target_secs > 0 {
                        (elapsed_ms as f64 / (st.target_secs as f64 * 1000.0)).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };

                    SetBkMode(mem_dc, TRANSPARENT as i32);

                    let font_name = to_wide("Segoe UI");
                    let hfont_title = CreateFontW(
                        -28, 0, 0, 0, FW_BOLD as i32, 0, 0, 0, 0, 0, 0, 0, 0, font_name.as_ptr(),
                    );
                    let hfont_sub = CreateFontW(
                        -16, 0, 0, 0, FW_NORMAL as i32, 0, 0, 0, 0, 0, 0, 0, 0, font_name.as_ptr(),
                    );
                    let hfont_timer = CreateFontW(
                        -36, 0, 0, 0, FW_BOLD as i32, 0, 0, 0, 0, 0, 0, 0, 0, font_name.as_ptr(),
                    );

                    // Title
                    let old_font = SelectObject(mem_dc, hfont_title as _);
                    SetTextColor(mem_dc, rgb(242, 243, 245));
                    let mut title_rc = RECT {
                        left: card_rc.left + 20,
                        top: card_rc.top + 24,
                        right: card_rc.right - 20,
                        bottom: card_rc.top + 68,
                    };
                    let mut title_w = to_wide(&st.title);
                    DrawTextW(
                        mem_dc,
                        title_w.as_mut_ptr(),
                        -1,
                        &mut title_rc,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );

                    // Subtitle
                    SelectObject(mem_dc, hfont_sub as _);
                    SetTextColor(mem_dc, rgb(148, 155, 164));
                    let mut sub_rc = RECT {
                        left: card_rc.left + 20,
                        top: card_rc.top + 68,
                        right: card_rc.right - 20,
                        bottom: card_rc.top + 96,
                    };
                    let mut sub_w = to_wide(&format!(
                        "Discord Quest Surface Active  •  App ID {}  •  WGC Stream Ready",
                        st.app_id
                    ));
                    DrawTextW(
                        mem_dc,
                        sub_w.as_mut_ptr(),
                        -1,
                        &mut sub_rc,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );

                    // Timer
                    SelectObject(mem_dc, hfont_timer as _);
                    SetTextColor(mem_dc, rgb(35, 165, 90));
                    let mut timer_rc = RECT {
                        left: card_rc.left + 20,
                        top: card_rc.top + 104,
                        right: card_rc.right - 20,
                        bottom: card_rc.top + 158,
                    };
                    let mut timer_w = to_wide(&format!(
                        "{:02}:{:02} remaining  ({:.0}%)",
                        rem_secs / 60,
                        rem_secs % 60,
                        pct * 100.0
                    ));
                    DrawTextW(
                        mem_dc,
                        timer_w.as_mut_ptr(),
                        -1,
                        &mut timer_rc,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );

                    // Progress bar track
                    let bar_left = card_rc.left + 40;
                    let bar_right = card_rc.right - 40;
                    let bar_w = (bar_right - bar_left).max(10);
                    let track_rc = RECT {
                        left: bar_left,
                        top: card_rc.top + 174,
                        right: bar_right,
                        bottom: card_rc.top + 186,
                    };
                    let track_brush = CreateSolidBrush(rgb(49, 51, 56));
                    FillRect(mem_dc, &track_rc, track_brush);
                    DeleteObject(track_brush as _);

                    // Progress bar fill
                    let fill_w = ((bar_w as f64) * pct).round() as i32;
                    if fill_w > 0 {
                        let fill_rc = RECT {
                            left: bar_left,
                            top: track_rc.top,
                            right: bar_left + fill_w,
                            bottom: track_rc.bottom,
                        };
                        FillRect(mem_dc, &fill_rc, accent_brush);
                    }

                    // Animated live frame pulse bar (ensures every frame has pixel delta for WGC video encoder!)
                    let pulse_span = 60.min(bar_w);
                    let travel = (bar_w - pulse_span).max(1) as u64;
                    let cycle = (elapsed_ms / 12) % (travel * 2);
                    let offset = if cycle <= travel {
                        cycle as i32
                    } else {
                        (travel * 2 - cycle) as i32
                    };
                    let pulse_rc = RECT {
                        left: bar_left + offset,
                        top: card_rc.top + 194,
                        right: bar_left + offset + pulse_span,
                        bottom: card_rc.top + 198,
                    };
                    let pulse_brush = CreateSolidBrush(rgb(35, 165, 90));
                    FillRect(mem_dc, &pulse_rc, pulse_brush);
                    DeleteObject(pulse_brush as _);

                    // Footer note
                    SelectObject(mem_dc, hfont_sub as _);
                    SetTextColor(mem_dc, rgb(130, 136, 145));
                    let mut foot_rc = RECT {
                        left: card_rc.left + 20,
                        top: card_rc.top + 210,
                        right: card_rc.right - 20,
                        bottom: card_rc.top + 244,
                    };
                    let mut foot_w = to_wide(
                        "Keep this window open (do not minimize for Stream Quests). Closes automatically when done.",
                    );
                    DrawTextW(
                        mem_dc,
                        foot_w.as_mut_ptr(),
                        -1,
                        &mut foot_rc,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );

                    SelectObject(mem_dc, old_font);
                    DeleteObject(hfont_title as _);
                    DeleteObject(hfont_sub as _);
                    DeleteObject(hfont_timer as _);
                }

                DeleteObject(accent_brush as _);

                BitBlt(hdc, 0, 0, width, height, mem_dc, 0, 0, SRCCOPY);

                SelectObject(mem_dc, old_bmp);
                DeleteObject(mem_bmp as _);
                DeleteDC(mem_dc);

                EndPaint(hwnd, &ps);
                0
            }
            WM_DESTROY => {
                KillTimer(hwnd, 1);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
