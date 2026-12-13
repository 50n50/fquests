use serde_json::json;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

/// Non-intrusively checks whether a local Discord Desktop client IPC pipe is active.
pub fn is_discord_ipc_available() -> bool {
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::Pipes::WaitNamedPipeW;

        // WaitNamedPipeW checks if a pipe server instance exists without consuming a connection
        for i in 0..10 {
            let name = format!(r"\\.\pipe\discord-ipc-{}", i);
            let wide: Vec<u16> = OsStr::new(&name)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                if WaitNamedPipeW(wide.as_ptr(), 1) != 0 {
                    return true;
                }
            }
        }
        false
    }

    #[cfg(not(windows))]
    {
        for i in 0..10 {
            if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
                if std::path::Path::new(&format!("{}/discord-ipc-{}", dir, i)).exists() {
                    return true;
                }
            }
            if std::path::Path::new(&format!("/tmp/discord-ipc-{}", i)).exists() {
                return true;
            }
        }
        false
    }
}

pub struct DiscordRpcSession {
    pipe: File,
    pid: u32,
}

impl DiscordRpcSession {
    /// Connects to the local Discord client's IPC pipe using `app_id` and announces `SET_ACTIVITY` for `pid`.
    pub fn connect_and_announce(app_id: &str, pid: u32, details: &str) -> Result<Self, String> {
        let mut pipe = Self::open_ipc_pipe()?;

        // 1. Handshake (Opcode 0)
        let handshake = json!({
            "v": 1,
            "client_id": app_id
        })
        .to_string();
        Self::write_frame(&mut pipe, 0, handshake.as_bytes())?;
        let _ = Self::read_frame(&mut pipe)?;

        // 2. SET_ACTIVITY (Opcode 1)
        let start_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let nonce = format!("fquests-{}-{}", pid, start_ts);
        let activity_payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": pid,
                "activity": {
                    "details": details,
                    "timestamps": {
                        "start": start_ts
                    },
                    "instance": false
                }
            },
            "nonce": nonce
        })
        .to_string();

        Self::write_frame(&mut pipe, 1, activity_payload.as_bytes())?;
        let _ = Self::read_frame(&mut pipe);

        Ok(Self { pipe, pid })
    }

    pub fn clear_and_close(&mut self) {
        let payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": self.pid,
                "activity": null
            },
            "nonce": "fquests-clear"
        })
        .to_string();
        let _ = Self::write_frame(&mut self.pipe, 1, payload.as_bytes());
    }

    fn open_ipc_pipe() -> Result<File, String> {
        for i in 0..10 {
            let path = format!(r"\\.\pipe\discord-ipc-{}", i);
            if let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) {
                return Ok(file);
            }
        }
        Err("Could not connect to Discord local IPC pipe (is Discord Desktop running?)".to_string())
    }

    fn write_frame(pipe: &mut File, opcode: u32, payload: &[u8]) -> Result<(), String> {
        let len = payload.len() as u32;
        let mut buf = Vec::with_capacity(8 + payload.len());
        buf.extend_from_slice(&opcode.to_le_bytes());
        buf.extend_from_slice(&len.to_le_bytes());
        buf.extend_from_slice(payload);
        pipe.write_all(&buf)
            .and_then(|_| pipe.flush())
            .map_err(|e| format!("IPC write error: {}", e))
    }

    fn read_frame(pipe: &mut File) -> Result<(u32, Vec<u8>), String> {
        let mut header = [0u8; 8];
        pipe.read_exact(&mut header)
            .map_err(|e| format!("IPC read header error: {}", e))?;
        let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        if len > 1024 * 1024 {
            return Err("IPC frame too large".to_string());
        }
        let mut data = vec![0u8; len];
        pipe.read_exact(&mut data)
            .map_err(|e| format!("IPC read body error: {}", e))?;
        Ok((opcode, data))
    }
}

impl Drop for DiscordRpcSession {
    fn drop(&mut self) {
        self.clear_and_close();
    }
}
