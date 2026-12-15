//! "Start with Windows" support via the per-user Run key
//! (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`).
//!
//! Using `HKCU` avoids elevation: any standard user can opt in or out, and
//! the entry only affects that user's logon session.

use std::io;
use std::path::Path;

use winreg::enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE};
use winreg::RegKey;

pub const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE_NAME: &str = "TermScope";

/// Builds the command line stored in the Run key: the quoted executable path
/// followed by optional arguments (quoted when they contain spaces).
pub fn build_command(exe_path: &Path, args: &[&str]) -> String {
    let mut command = format!("\"{}\"", exe_path.display());
    for arg in args {
        command.push(' ');
        if arg.contains(' ') {
            command.push('"');
            command.push_str(arg);
            command.push('"');
        } else {
            command.push_str(arg);
        }
    }
    command
}

/// Reads the command line currently registered for TermScope, if any.
pub fn read_command() -> Option<String> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY_PATH)
        .and_then(|key| key.get_value::<String, _>(RUN_VALUE_NAME))
        .ok()
}

pub fn is_enabled() -> bool {
    read_command().is_some()
}

/// Registers `exe_path` (with optional arguments) to start when this user
/// signs in. Returns the command that was written.
pub fn enable(exe_path: &Path, args: &[&str]) -> Result<String, String> {
    let command = build_command(exe_path, args);
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(RUN_KEY_PATH)
        .map_err(|err| format!("open Run key: {err}"))?
        .0;
    key.set_value(RUN_VALUE_NAME, &command)
        .map_err(|err| format!("write Run value: {err}"))?;
    Ok(command)
}

/// Removes the Run entry. Succeeds when it is already absent.
pub fn disable() -> Result<(), String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    match hkcu.open_subkey_with_flags(RUN_KEY_PATH, KEY_QUERY_VALUE | KEY_SET_VALUE) {
        Ok(key) => match key.delete_value(RUN_VALUE_NAME) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("delete Run value: {err}")),
        },
        Err(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_quoted_correctly() {
        let exe = Path::new(r"D:\apps\TermScope\TermScope.exe");
        assert_eq!(
            build_command(exe, &[]),
            r#""D:\apps\TermScope\TermScope.exe""#
        );
        assert_eq!(
            build_command(exe, &["--minimized"]),
            r#""D:\apps\TermScope\TermScope.exe" --minimized"#
        );
        assert_eq!(
            build_command(Path::new(r"C:\Program Files\My App\app.exe"), &["--title", "hello world"]),
            r#""C:\Program Files\My App\app.exe" --title "hello world""#
        );
    }
}
