//! Console bridge: attaches to another process's console (ConPTY such as
//! Windows Terminal tabs, or a classic conhost window), mirrors the visible
//! screen and injects keyboard input so both sides stay in sync.
//!
//! The bridge runs as a hidden helper process:
//! `TermScope.exe --console-bridge <pid>` (or `termscope-cli.exe`). It talks
//! newline-delimited JSON with its parent over the inherited stdin/stdout
//! pipes and uses `AttachConsole` + `CONIN$`/`CONOUT$` for the target console.
//!
//! Important safety properties:
//! - The target shell is never terminated by the bridge; detaching (closing
//!   our stdin) simply ends the bridge and leaves the console untouched.
//! - The original pipe handles are duplicated before `FreeConsole` /
//!   `AttachConsole` so the IPC channel is independent of console state.
//! - Everything is same-session / same-user; elevated consoles fail to attach
//!   and are reported as an `attach failed` exit reason.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS, GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Console::{
    AttachConsole, FreeConsole, GetConsoleScreenBufferInfo, GetConsoleTitleW, GetStdHandle,
    ReadConsoleOutputCharacterW, WriteConsoleInputW, CONSOLE_SCREEN_BUFFER_INFO, COORD,
    INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT, KEY_EVENT_RECORD, KEY_EVENT_RECORD_0, STD_HANDLE,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};
use windows::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, VkKeyScanW};

/// Wire protocol between the parent process and the console bridge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum BridgeMessage {
    /// Bridge -> parent: the complete visible screen of the target console.
    Screen {
        cols: u16,
        rows: u16,
        cursor_x: u16,
        cursor_y: u16,
        title: String,
        lines: Vec<String>,
    },
    /// Parent -> bridge: raw terminal input (printable text and escape
    /// sequences produced by xterm.js).
    Input {
        data: String,
    },
    /// Bridge -> parent: final message before the bridge exits.
    Exit {
        reason: String,
    },
}

const ENHANCED_KEY: u32 = 0x0100;
const LEFT_ALT_PRESSED: u32 = 0x0002;
const LEFT_CTRL_PRESSED: u32 = 0x0008;
const SHIFT_PRESSED: u32 = 0x0010;

const VK_BACK: u16 = 0x08;
const VK_TAB: u16 = 0x09;
const VK_RETURN: u16 = 0x0D;
const VK_ESCAPE: u16 = 0x1B;
const VK_PRIOR: u16 = 0x21;
const VK_NEXT: u16 = 0x22;
const VK_END: u16 = 0x23;
const VK_HOME: u16 = 0x24;
const VK_LEFT: u16 = 0x25;
const VK_UP: u16 = 0x26;
const VK_RIGHT: u16 = 0x27;
const VK_DOWN: u16 = 0x28;
const VK_DELETE: u16 = 0x2E;

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        // SAFETY: the guard owns this handle exclusively and closes it once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ScreenFrame {
    cols: u16,
    rows: u16,
    cursor_x: u16,
    cursor_y: u16,
    title: String,
    lines: Vec<String>,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn duplicate_std_handle(std_id: STD_HANDLE) -> Option<File> {
    // SAFETY: GetStdHandle reads our own standard handle; invalid results become Err.
    let original = unsafe { GetStdHandle(std_id) }.ok()?;
    if original.is_invalid() || original.0.is_null() {
        return None;
    }
    let mut duplicate = HANDLE::default();
    // SAFETY: GetCurrentProcess returns a valid pseudo-handle and has no preconditions.
    let process = unsafe { GetCurrentProcess() };
    // SAFETY: duplicates our own handle into the current process with identical access.
    let result = unsafe {
        DuplicateHandle(
            process,
            original,
            process,
            &mut duplicate,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )
    };
    result.ok()?;
    // SAFETY: `duplicate` is a new owned handle; File assumes ownership.
    Some(unsafe { File::from_raw_handle(duplicate.0 as RawHandle) })
}

fn open_console_device(name: &str) -> Option<HandleGuard> {
    let wide_name = wide(name);
    // SAFETY: `wide_name` is a live null-terminated UTF-16 string; console
    // devices are opened as existing files with shared read/write access.
    let handle = unsafe {
        CreateFileW(
            PCWSTR::from_raw(wide_name.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        )
    }
    .ok()?;
    Some(HandleGuard(handle))
}

/// Runs the console bridge for `target_pid` until the parent closes our stdin
/// or the target console disappears. Returns a process exit code.
pub fn run_console_bridge(target_pid: u32) -> i32 {
    if target_pid == 0 || target_pid == current_process_id() {
        return 2;
    }
    let Some(stdin) = duplicate_std_handle(STD_INPUT_HANDLE) else {
        return 2;
    };
    let Some(mut stdout) = duplicate_std_handle(STD_OUTPUT_HANDLE) else {
        return 2;
    };
    let send = |stdout: &mut File, message: &BridgeMessage| -> bool {
        match serde_json::to_string(message) {
            Ok(line) => writeln!(stdout, "{line}").is_ok() && stdout.flush().is_ok(),
            Err(_) => false,
        }
    };
    let fail = |stdout: &mut File, reason: String| -> i32 {
        let _ = send(stdout, &BridgeMessage::Exit { reason });
        1
    };

    // Detach from any console of our own before attaching to the target.
    // SAFETY: FreeConsole simply detaches; failing means we had no console.
    let _ = unsafe { FreeConsole() };
    // SAFETY: AttachConsole connects to the target process's console
    // (ConPTY-hosted or classic conhost).
    if let Err(err) = unsafe { AttachConsole(target_pid) } {
        return fail(&mut stdout, format!("attach failed: {err}"));
    }
    let Some(conout) = open_console_device("CONOUT$") else {
        return fail(&mut stdout, "open CONOUT$ failed".to_string());
    };
    let Some(conin) = open_console_device("CONIN$") else {
        return fail(&mut stdout, "open CONIN$ failed".to_string());
    };

    let conin_raw = conin.0 .0 as isize;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let input_thread = thread::Builder::new()
        .name("termscope-console-bridge-input".to_string())
        .spawn(move || {
            let reader = BufReader::new(stdin);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if let Ok(BridgeMessage::Input { data }) =
                    serde_json::from_str::<BridgeMessage>(&line)
                {
                    // SAFETY: the reconstructed handle refers to the CONIN$ handle
                    // kept alive by the main thread for the process lifetime.
                    inject_text(HANDLE(conin_raw as *mut core::ffi::c_void), &data);
                }
            }
            stop_thread.store(true, Ordering::SeqCst);
        });
    if input_thread.is_err() {
        return fail(&mut stdout, "spawn input thread failed".to_string());
    }

    let mut last_frame: Option<ScreenFrame> = None;
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        match read_screen(conout.0) {
            Some(frame) => {
                if last_frame.as_ref() != Some(&frame) {
                    let message = BridgeMessage::Screen {
                        cols: frame.cols,
                        rows: frame.rows,
                        cursor_x: frame.cursor_x,
                        cursor_y: frame.cursor_y,
                        title: frame.title.clone(),
                        lines: frame.lines.clone(),
                    };
                    if !send(&mut stdout, &message) {
                        break;
                    }
                    last_frame = Some(frame);
                }
            }
            None => {
                let _ = send(
                    &mut stdout,
                    &BridgeMessage::Exit {
                        reason: "target_closed".to_string(),
                    },
                );
                break;
            }
        }
        thread::sleep(Duration::from_millis(160));
    }
    let _ = send(
        &mut stdout,
        &BridgeMessage::Exit {
            reason: "detached".to_string(),
        },
    );
    0
}

fn current_process_id() -> u32 {
    // SAFETY: GetCurrentProcessId has no preconditions.
    unsafe { GetCurrentProcessId() }
}

fn read_screen(handle: HANDLE) -> Option<ScreenFrame> {
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: `handle` is an open console screen buffer handle.
    unsafe { GetConsoleScreenBufferInfo(handle, &mut info) }.ok()?;
    let cols = info.dwSize.X.max(1) as u16;
    let window_rows = (info.srWindow.Bottom - info.srWindow.Top + 1).max(1) as usize;
    let rows = window_rows.min(200);
    let mut lines = Vec::with_capacity(rows);
    let mut buffer = vec![0u16; cols as usize];
    for row in 0..rows {
        let y = info.srWindow.Top + row as i16;
        let mut read = 0u32;
        // SAFETY: `buffer` is a live mutable slice of `cols` u16; the handle is valid.
        unsafe {
            ReadConsoleOutputCharacterW(handle, &mut buffer, COORD { X: 0, Y: y }, &mut read)
        }
        .ok()?;
        let used = (read as usize).min(buffer.len());
        let line = String::from_utf16_lossy(&buffer[..used])
            .trim_end()
            .to_string();
        lines.push(line);
    }
    let cursor_x = (info.dwCursorPosition.X - info.srWindow.Left).clamp(0, cols as i16 - 1) as u16;
    let cursor_y =
        (info.dwCursorPosition.Y - info.srWindow.Top).clamp(0, rows as i16 - 1) as u16;
    let mut title_buffer = [0u16; 512];
    // SAFETY: title_buffer is a valid mutable buffer sized for GetConsoleTitleW.
    let title_len = unsafe { GetConsoleTitleW(&mut title_buffer) } as usize;
    let title = String::from_utf16_lossy(&title_buffer[..title_len.min(title_buffer.len())])
        .trim()
        .to_string();
    Some(ScreenFrame {
        cols,
        rows: rows as u16,
        cursor_x,
        cursor_y,
        title,
        lines,
    })
}

fn inject_text(conin: HANDLE, data: &str) {
    let records = input_to_records(data);
    if records.is_empty() {
        return;
    }
    let mut written = 0u32;
    // SAFETY: `conin` is a valid console input handle kept alive by the process.
    let _ = unsafe { WriteConsoleInputW(conin, &records, &mut written) };
}

fn push_key(records: &mut Vec<INPUT_RECORD>, vk: u16, scan: u16, ch: char, control: u32) {
    for down in [true, false] {
        records.push(INPUT_RECORD {
            EventType: KEY_EVENT as u16,
            Event: INPUT_RECORD_0 {
                KeyEvent: KEY_EVENT_RECORD {
                    bKeyDown: down.into(),
                    wRepeatCount: 1,
                    wVirtualKeyCode: vk,
                    wVirtualScanCode: scan,
                    uChar: KEY_EVENT_RECORD_0 {
                        UnicodeChar: ch as u16,
                    },
                    dwControlKeyState: control,
                },
            },
        });
    }
}

fn scan_code_for(vk: u16) -> u16 {
    // SAFETY: MapVirtualKeyW has no pointer arguments; map type 0 = VK_TO_VSC.
    unsafe { MapVirtualKeyW(vk as u32, Default::default()) as u16 }
}

/// Converts terminal input bytes (printable characters and xterm.js escape
/// sequences) into Win32 `INPUT_RECORD`s injected into the target console.
pub(crate) fn input_to_records(data: &str) -> Vec<INPUT_RECORD> {
    let chars: Vec<char> = data.chars().collect();
    let mut records = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\x1b' {
            // CSI / SS3 sequences emitted by xterm.js for special keys.
            if index + 2 < chars.len() && (chars[index + 1] == '[' || chars[index + 1] == 'O') {
                let code = chars[index + 2];
                let mapped: Option<(u16, u16, bool)> = match code {
                    'A' => Some((VK_UP, 0x48, true)),
                    'B' => Some((VK_DOWN, 0x50, true)),
                    'C' => Some((VK_RIGHT, 0x4D, true)),
                    'D' => Some((VK_LEFT, 0x4B, true)),
                    'H' => Some((VK_HOME, 0x47, true)),
                    'F' => Some((VK_END, 0x4F, true)),
                    _ => None,
                };
                if let Some((vk, scan, enhanced)) = mapped {
                    push_key(
                        &mut records,
                        vk,
                        scan,
                        '\0',
                        if enhanced { ENHANCED_KEY } else { 0 },
                    );
                    index += 3;
                    continue;
                }
                if index + 3 < chars.len() && chars[index + 3] == '~' {
                    let tilde: Option<(u16, u16)> = match code {
                        '3' => Some((VK_DELETE, 0x53)),
                        '5' => Some((VK_PRIOR, 0x49)),
                        '6' => Some((VK_NEXT, 0x51)),
                        _ => None,
                    };
                    if let Some((vk, scan)) = tilde {
                        push_key(&mut records, vk, scan, '\0', ENHANCED_KEY);
                        index += 4;
                        continue;
                    }
                }
            }
            push_key(&mut records, VK_ESCAPE, 0x01, '\x1b', 0);
            index += 1;
            continue;
        }
        match ch {
            '\r' => push_key(&mut records, VK_RETURN, 0x1C, '\r', 0),
            '\n' => {}
            '\t' => push_key(&mut records, VK_TAB, 0x0F, '\t', 0),
            '\u{7f}' | '\u{08}' => push_key(&mut records, VK_BACK, 0x0E, '\u{08}', 0),
            control if (control as u32) < 0x20 => {
                // Ctrl+letter (e.g. \x03 -> Ctrl+C).
                let letter = (control as u8).wrapping_add(0x40) as u16; // 0x01 -> 'A'
                push_key(
                    &mut records,
                    letter,
                    scan_code_for(letter),
                    control,
                    LEFT_CTRL_PRESSED,
                );
            }
            printable => {
                // SAFETY: VkKeyScanW translates a character using the active layout.
                let key_scan = unsafe { VkKeyScanW(printable as u16) };
                if key_scan == -1 {
                    // Characters outside the keyboard layout (e.g. CJK) are sent
                    // as pure Unicode key events.
                    push_key(&mut records, 0, 0, printable, 0);
                } else {
                    let vk = (key_scan & 0xFF) as u16;
                    let modifiers = ((key_scan >> 8) & 0xFF) as u32;
                    let mut state = 0u32;
                    if modifiers & 1 != 0 {
                        state |= SHIFT_PRESSED;
                    }
                    if modifiers & 2 != 0 {
                        state |= LEFT_CTRL_PRESSED;
                    }
                    if modifiers & 4 != 0 {
                        state |= LEFT_ALT_PRESSED;
                    }
                    push_key(&mut records, vk, scan_code_for(vk), printable, state);
                }
            }
        }
        index += 1;
    }
    records
}

#[cfg(test)]
mod tests {
    use super::*;

    fn messages(records: &[INPUT_RECORD]) -> Vec<(i32, u16, u16, u16, u32)> {
        records
            .iter()
            .map(|record| {
                // SAFETY: tests only construct KEY_EVENT records.
                let key = unsafe { record.Event.KeyEvent };
                // SAFETY: tests only construct KEY_EVENT records with UnicodeChar set.
                let unicode = unsafe { key.uChar.UnicodeChar };
                (
                    key.bKeyDown.as_bool() as i32,
                    key.wVirtualKeyCode,
                    key.wVirtualScanCode,
                    unicode,
                    key.dwControlKeyState,
                )
            })
            .collect()
    }

    #[test]
    fn enter_and_text_become_key_pairs() {
        let records = input_to_records("hi\r");
        let parsed = messages(&records);
        assert_eq!(records.len(), 6, "3 key presses * (down + up)");
        assert!(parsed.iter().any(|(down, vk, scan, ch, _)| {
            *down == 1 && *vk == VK_RETURN && *scan == 0x1C && *ch == '\r' as u16
        }));
        let text: String = parsed
            .iter()
            .filter(|(down, _, _, _, _)| *down == 1)
            .filter_map(|(_, _, _, ch, _)| char::from_u32(u32::from(*ch)))
            .collect();
        assert!(text.contains('h') && text.contains('i'));
    }

    #[test]
    fn backspace_tab_and_ctrl_c_are_mapped() {
        let records = input_to_records("\u{7f}\t\x03");
        let parsed = messages(&records);
        assert!(parsed
            .iter()
            .any(|(down, vk, scan, _, _)| *down == 1 && *vk == VK_BACK && *scan == 0x0E));
        assert!(parsed
            .iter()
            .any(|(down, vk, scan, _, _)| *down == 1 && *vk == VK_TAB && *scan == 0x0F));
        assert!(parsed
            .iter()
            .any(|(down, vk, _, _, ctrl)| *down == 1 && *vk == 0x43 && *ctrl == LEFT_CTRL_PRESSED));
    }

    #[test]
    fn arrow_escape_sequences_are_decoded() {
        for (sequence, vk) in [
            ("\x1b[A", VK_UP),
            ("\x1b[B", VK_DOWN),
            ("\x1b[C", VK_RIGHT),
            ("\x1b[D", VK_LEFT),
            ("\x1bOA", VK_UP),
        ] {
            let parsed = messages(&input_to_records(sequence));
            assert_eq!(parsed.len(), 2, "one key pair for {sequence:?}");
            assert_eq!(parsed[0].1, vk, "sequence {sequence:?}");
            assert!(parsed[0].4 & ENHANCED_KEY != 0);
        }
        let delete = messages(&input_to_records("\x1b[3~"));
        assert_eq!(delete.len(), 2);
        assert_eq!(delete[0].1, VK_DELETE);
    }

    #[test]
    fn wire_protocol_round_trips() {
        let message = BridgeMessage::Screen {
            cols: 80,
            rows: 2,
            cursor_x: 3,
            cursor_y: 1,
            title: "cmd".to_string(),
            lines: vec!["hello".to_string(), "world".to_string()],
        };
        let encoded = serde_json::to_string(&message).expect("encode");
        assert!(encoded.contains("\"t\":\"screen\""));
        let decoded: BridgeMessage = serde_json::from_str(&encoded).expect("decode");
        assert_eq!(decoded, message);
        let input: BridgeMessage =
            serde_json::from_str("{\"t\":\"input\",\"data\":\"ls\\r\"}").expect("decode input");
        assert_eq!(
            input,
            BridgeMessage::Input {
                data: "ls\r".to_string()
            }
        );
    }
}
