//! Persistent multi-session workspace profiles shared by every UI window.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_WORKSPACE_SESSIONS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSessionSpec {
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_color")]
    pub color: String,
    pub sessions: Vec<WorkspaceSessionSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceProfile {
    pub id: String,
    pub name: String,
    pub description: String,
    pub color: String,
    pub sessions: Vec<WorkspaceSessionSpec>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct WorkspaceFile {
    version: u32,
    profiles: Vec<WorkspaceProfile>,
}

pub struct WorkspaceStore {
    path: PathBuf,
    profiles: Mutex<Vec<WorkspaceProfile>>,
}

fn default_color() -> String {
    "#f29f58".to_string()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn clean_opt(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

pub fn validate_workspace_input(input: &WorkspaceInput) -> Result<(), String> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 40 {
        return Err("工作区名称不能为空且不能超过 40 个字符".to_string());
    }
    if input.sessions.is_empty() || input.sessions.len() > MAX_WORKSPACE_SESSIONS {
        return Err(format!("每个工作区需包含 1–{MAX_WORKSPACE_SESSIONS} 个会话"));
    }
    if input.description.chars().count() > 160 {
        return Err("工作区描述不能超过 160 个字符".to_string());
    }
    for spec in &input.sessions {
        for text in [spec.shell.as_deref(), spec.cwd.as_deref(), spec.title.as_deref(), spec.command.as_deref()]
            .into_iter()
            .flatten()
        {
            if text.contains('\0') || text.len() > 512 {
                return Err("会话字段包含非法字符或超过长度上限".to_string());
            }
        }
        if spec.command.as_deref().is_some_and(|cmd| cmd.contains('\n') || cmd.contains('\r')) {
            return Err("启动命令仅支持单行，换行符被拒绝".to_string());
        }
    }
    Ok(())
}

fn normalized_input(mut input: WorkspaceInput) -> WorkspaceInput {
    input.name = input.name.trim().to_string();
    input.description = input.description.trim().to_string();
    if !input.color.starts_with('#') || input.color.len() != 7 {
        input.color = default_color();
    }
    for spec in &mut input.sessions {
        spec.shell = clean_opt(spec.shell.take());
        spec.cwd = clean_opt(spec.cwd.take());
        spec.title = clean_opt(spec.title.take());
        spec.command = clean_opt(spec.command.take());
        if spec.args.as_ref().is_some_and(Vec::is_empty) {
            spec.args = None;
        }
    }
    input
}

fn default_presets() -> Vec<WorkspaceProfile> {
    let now = now_ms();
    [
        (
            "全栈协同开发",
            "前端与后端并列调试，自动进入常用检查命令",
            "#f29f58",
            vec![
                ("前端工作台", "npm run dev"),
                ("后端与接口巡检", "git status"),
            ],
        ),
        (
            "Rust 构建矩阵",
            "检查、测试与版本状态三线并行",
            "#e9c46a",
            vec![
                ("Cargo Check", "cargo check"),
                ("Cargo Test", "cargo test --workspace"),
                ("仓库状态", "git status"),
            ],
        ),
        (
            "系统应急诊断",
            "进程、网络与系统信息快速排障",
            "#83bfa3",
            vec![
                ("进程快照", "tasklist | sort /+60"),
                ("网络连接", "netstat -ano"),
            ],
        ),
    ]
    .into_iter()
    .map(|(name, description, color, items)| WorkspaceProfile {
        id: format!("preset-{}", Uuid::new_v4().simple()),
        name: name.to_string(),
        description: description.to_string(),
        color: color.to_string(),
        sessions: items
            .into_iter()
            .map(|(title, command)| WorkspaceSessionSpec {
                shell: Some("powershell.exe".to_string()),
                args: None,
                cwd: None,
                title: Some(title.to_string()),
                command: Some(command.to_string()),
            })
            .collect(),
        created_at_ms: now,
        updated_at_ms: now,
    })
    .collect()
}

impl WorkspaceStore {
    pub fn default_path() -> PathBuf {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("TermScope")
            .join("workspaces.json")
    }

    pub fn load(path: impl Into<PathBuf>) -> Self {
        Self::load_with_seed(path, true)
    }

    pub fn load_with_seed(path: impl Into<PathBuf>, seed: bool) -> Self {
        let path = path.into();
        let profiles = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<WorkspaceFile>(&text).ok())
            .map(|file| file.profiles)
            .unwrap_or_else(|| if seed { default_presets() } else { Vec::new() });
        let store = Self {
            path,
            profiles: Mutex::new(profiles),
        };
        if seed {
            let _ = store.persist_locked(&store.profiles.lock().unwrap_or_else(|e| e.into_inner()));
        }
        store
    }

    fn persist_locked(&self, profiles: &[WorkspaceProfile]) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("无法创建工作区目录：{e}"))?;
        }
        let payload = serde_json::to_vec_pretty(&WorkspaceFile {
            version: 1,
            profiles: profiles.to_vec(),
        })
        .map_err(|e| format!("无法序列化工作区：{e}"))?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, &payload).map_err(|e| format!("无法写入工作区临时文件：{e}"))?;
        fs::rename(&tmp, &self.path).or_else(|_| {
            fs::write(&self.path, &payload)
                .map_err(|e| format!("无法保存工作区配置：{e}"))?;
            Ok(())
        })
    }

    pub fn list(&self) -> Vec<WorkspaceProfile> {
        self.profiles
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn get(&self, id: &str) -> Option<WorkspaceProfile> {
        self.profiles
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|p| p.id == id)
            .cloned()
    }

    pub fn create(&self, input: WorkspaceInput) -> Result<WorkspaceProfile, String> {
        validate_workspace_input(&input)?;
        let input = normalized_input(input);
        let now = now_ms();
        let profile = WorkspaceProfile {
            id: Uuid::new_v4().to_string(),
            name: input.name,
            description: input.description,
            color: input.color,
            sessions: input.sessions,
            created_at_ms: now,
            updated_at_ms: now,
        };
        let mut guard = self.profiles.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = guard.clone();
        next.push(profile.clone());
        self.persist_locked(&next)?;
        *guard = next;
        Ok(profile)
    }

    pub fn update(&self, id: &str, input: WorkspaceInput) -> Result<Option<WorkspaceProfile>, String> {
        validate_workspace_input(&input)?;
        let input = normalized_input(input);
        let mut guard = self.profiles.lock().unwrap_or_else(|e| e.into_inner());
        let Some(index) = guard.iter().position(|p| p.id == id) else {
            return Ok(None);
        };
        let mut updated = guard[index].clone();
        updated.name = input.name;
        updated.description = input.description;
        updated.color = input.color;
        updated.sessions = input.sessions;
        updated.updated_at_ms = now_ms();
        let mut next = guard.clone();
        next[index] = updated.clone();
        self.persist_locked(&next)?;
        *guard = next;
        Ok(Some(updated))
    }

    pub fn delete(&self, id: &str) -> Result<bool, String> {
        let mut guard = self.profiles.lock().unwrap_or_else(|e| e.into_inner());
        let next: Vec<_> = guard.iter().filter(|p| p.id != id).cloned().collect();
        if next.len() == guard.len() {
            return Ok(false);
        }
        self.persist_locked(&next)?;
        *guard = next;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("termscope-ws-{tag}-{}.json", Uuid::new_v4()))
    }

    fn input(name: &str) -> WorkspaceInput {
        WorkspaceInput {
            name: name.to_string(),
            description: "测试工作区".to_string(),
            color: "#f29f58".to_string(),
            sessions: vec![WorkspaceSessionSpec {
                shell: Some("cmd.exe".to_string()),
                args: None,
                cwd: None,
                title: Some("主会话".to_string()),
                command: Some("echo ok".to_string()),
            }],
        }
    }

    #[test]
    fn workspace_crud_persists_and_reloads() {
        let path = temp_file("crud");
        let store = WorkspaceStore::load_with_seed(&path, false);
        let created = store.create(input("开发环境")).expect("create");
        assert_eq!(store.list().len(), 1);
        let reloaded = WorkspaceStore::load_with_seed(&path, false);
        assert_eq!(reloaded.get(&created.id), Some(created.clone()));
        let mut edit = input("已改名");
        edit.sessions.push(WorkspaceSessionSpec {
            shell: None,
            args: None,
            cwd: None,
            title: None,
            command: None,
        });
        let updated = store.update(&created.id, edit).expect("update").expect("found");
        assert_eq!(updated.sessions.len(), 2);
        assert_eq!(updated.name, "已改名");
        assert!(store.delete(&created.id).expect("delete"));
        assert!(!store.delete(&created.id).expect("delete again"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn workspace_validation_rejects_empty_oversized_and_multiline() {
        assert!(validate_workspace_input(&input("")).is_err());
        let mut too_many = input("太多会话");
        too_many.sessions = (0..=MAX_WORKSPACE_SESSIONS)
            .map(|_| input("x").sessions.remove(0))
            .collect();
        assert!(validate_workspace_input(&too_many).is_err());
        let mut multiline = input("多行");
        multiline.sessions[0].command = Some("echo a\necho b".to_string());
        assert!(validate_workspace_input(&multiline).is_err());
    }
}
