//! Process safety policy: the guard rails that sit in front of every kill.
//!
//! The policy is platform-independent on purpose: callers supply the
//! OS-derived `critical` flag, and the rest is enforced from the protected
//! name list and PID identity rules.

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Process names (case-insensitive) that must never be terminated from
/// TermScope, even with `--force`. These are core Windows processes whose
/// death causes a bugcheck, a logon-session loss or a broken security stack.
pub const PROTECTED_WINDOWS_PROCESSES: &[&str] = &[
    "system",
    "system idle process",
    "registry",
    "secure system",
    "memory compression",
    "memcompression",
    "system interrupts",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "lsaiso.exe",
    "fontdrvhost.exe",
    "dwm.exe",
    "msmpeng.exe",
    "securityhealthservice.exe",
    "smartscreen.exe",
];

/// Why a termination request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KillDenyReason {
    /// PID 0, the idle pseudo-process.
    SystemIdle,
    /// PID 4 / "System", the kernel pseudo-process.
    SystemProcess,
    /// TermScope must not terminate itself.
    SelfProcess,
    /// The OS marks the process as critical (`IsProcessCritical`).
    CriticalProcess,
    /// The process is on the hard-coded protected list.
    ProtectedName,
    /// The process could not be inspected (typically needs elevation).
    NotAccessible,
}

impl fmt::Display for KillDenyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::SystemIdle => "system idle process (pid 0)",
            Self::SystemProcess => "system kernel process (pid 4)",
            Self::SelfProcess => "TermScope itself",
            Self::CriticalProcess => "OS-critical process",
            Self::ProtectedName => "protected system process",
            Self::NotAccessible => "access denied (run TermScope as administrator)",
        };
        f.write_str(text)
    }
}

/// A refusal produced by [`SafetyPolicy::check_kill`].
#[derive(Debug, Clone, Error, PartialEq, Eq, Serialize, Deserialize)]
#[error("refusing to terminate pid {pid} ({name}): {reason}")]
pub struct KillDenied {
    pub pid: u32,
    pub name: String,
    pub reason: KillDenyReason,
}

/// Guard rails evaluated before any process is touched.
#[derive(Debug, Clone)]
pub struct SafetyPolicy {
    protected_names: HashSet<String>,
}

impl Default for SafetyPolicy {
    fn default() -> Self {
        Self::windows_default()
    }
}

impl SafetyPolicy {
    /// Policy with the built-in Windows protection list.
    pub fn windows_default() -> Self {
        Self {
            protected_names: PROTECTED_WINDOWS_PROCESSES
                .iter()
                .map(|name| name.to_ascii_lowercase())
                .collect(),
        }
    }

    /// Adds an extra protected name (lower-cased for comparison).
    pub fn protect_name(&mut self, name: &str) {
        self.protected_names.insert(name.trim().to_ascii_lowercase());
    }

    pub fn is_protected_name(&self, name: &str) -> bool {
        self.protected_names.contains(&name.trim().to_ascii_lowercase())
    }

    /// Returns `Ok(())` only if terminating this process is allowed.
    ///
    /// `critical` must come from the OS (`IsProcessCritical`); `self_pid` is
    /// the PID of the TermScope process issuing the request.
    pub fn check_kill(
        &self,
        pid: u32,
        name: &str,
        critical: bool,
        self_pid: u32,
    ) -> Result<(), KillDenied> {
        let lower = name.trim().to_ascii_lowercase();
        let reason = if pid == 0 {
            Some(KillDenyReason::SystemIdle)
        } else if pid == 4 || lower == "system" {
            Some(KillDenyReason::SystemProcess)
        } else if pid == self_pid {
            Some(KillDenyReason::SelfProcess)
        } else if critical {
            Some(KillDenyReason::CriticalProcess)
        } else if self.protected_names.contains(&lower) {
            Some(KillDenyReason::ProtectedName)
        } else {
            None
        };

        match reason {
            Some(reason) => Err(KillDenied {
                pid,
                name: name.to_string(),
                reason,
            }),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SELF_PID: u32 = 4242;

    fn policy() -> SafetyPolicy {
        SafetyPolicy::windows_default()
    }

    #[test]
    fn ordinary_user_process_is_allowed() {
        let p = policy();
        assert!(p.check_kill(1000, "explorer.exe", false, SELF_PID).is_ok());
        assert!(p.check_kill(1001, "chrome.exe", false, SELF_PID).is_ok());
    }

    #[test]
    fn system_processes_are_denied() {
        let p = policy();
        assert_eq!(
            p.check_kill(0, "System Idle Process", false, SELF_PID)
                .expect_err("expected kill to be denied")
                .reason,
            KillDenyReason::SystemIdle
        );
        assert_eq!(
            p.check_kill(4, "System", false, SELF_PID).expect_err("expected kill to be denied").reason,
            KillDenyReason::SystemProcess
        );
        // Even if the reported name differs, "System" is pinned by name.
        assert_eq!(
            p.check_kill(77, "system", false, SELF_PID).expect_err("expected kill to be denied").reason,
            KillDenyReason::SystemProcess
        );
    }

    #[test]
    fn self_and_critical_are_denied() {
        let p = policy();
        assert_eq!(
            p.check_kill(SELF_PID, "termscope.exe", false, SELF_PID)
                .expect_err("expected kill to be denied")
                .reason,
            KillDenyReason::SelfProcess
        );
        assert_eq!(
            p.check_kill(1234, "whatever.exe", true, SELF_PID)
                .expect_err("expected kill to be denied")
                .reason,
            KillDenyReason::CriticalProcess
        );
    }

    #[test]
    fn protected_names_match_case_insensitively() {
        let p = policy();
        for name in ["csrss.exe", "CSRSS.EXE", " Lsass.exe ", "dwm.exe", "MsMpEng.exe"] {
            assert_eq!(
                p.check_kill(500, name, false, SELF_PID).expect_err("expected kill to be denied").reason,
                KillDenyReason::ProtectedName,
                "expected {name} to be protected"
            );
        }
        assert!(p.is_protected_name("winlogon.exe"));
        assert!(!p.is_protected_name("notepad.exe"));
    }

    #[test]
    fn custom_names_can_be_protected() {
        let mut p = policy();
        p.protect_name("MyDaemon.exe");
        assert!(p.check_kill(800, "mydaemon.exe", false, SELF_PID).is_err());
    }

    #[test]
    fn deny_reason_display_is_human_readable() {
        let err = policy()
            .check_kill(500, "csrss.exe", false, SELF_PID)
            .expect_err("expected kill to be denied");
        let text = err.to_string();
        assert!(text.contains("csrss.exe"));
        assert!(text.contains("protected system process"));
    }
}
