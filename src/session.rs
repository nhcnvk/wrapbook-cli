//! Local CLI state: the pinned project/timecard and staged (unsaved) day edits.
//!
//! Wrapbook itself is the source of truth. This file only remembers what the user
//! is working on between one-shot commands, and holds day edits until
//! `timecard save --apply` sends them. Same file and format as the Python version.

use crate::error::{Result, WbError};
use serde_json::{Map, Value, json};
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;

pub fn state_dir() -> PathBuf {
    std::env::var_os("WRAPBOOK_CLI_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::backend::home().join(".config").join("wrapbook-cli"))
}

pub struct Session {
    pub path: PathBuf,
    pub data: Map<String, Value>,
    pub modified: bool,
}

impl Session {
    pub fn load(path: Option<PathBuf>) -> Session {
        let path = path.unwrap_or_else(|| state_dir().join("session.json"));
        let mut data = match json!({"project_id": null, "project_name": null, "submission_id": null,
                                     "week_ending": null, "week_start": null, "staged": {}, "config": {}}) {
            Value::Object(m) => m,
            _ => unreachable!(),
        };
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(Value::Object(m)) = serde_json::from_str::<Value>(if text.trim().is_empty() { "{}" } else { &text }) {
                for (k, v) in m {
                    data.insert(k, v);
                }
            }
        Session { path, data, modified: false }
    }

    pub fn get(&self, key: &str) -> &Value {
        self.data.get(key).unwrap_or(&Value::Null)
    }

    pub fn get_i64(&self, key: &str) -> Option<i64> {
        self.get(key).as_i64()
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key).as_str()
    }

    // pinning -------------------------------------------------------------

    pub fn use_project(&mut self, project_id: i64, name: Option<&str>) {
        if self.get_i64("project_id") != Some(project_id) {
            for k in ["submission_id", "week_ending", "week_start"] {
                self.data.insert(k.into(), Value::Null);
            }
            self.data.insert("staged".into(), json!({}));
        }
        self.data.insert("project_id".into(), json!(project_id));
        self.data.insert("project_name".into(), json!(name));
        self.modified = true;
    }

    pub fn use_timecard(&mut self, submission_id: i64, week_ending: Option<&str>, week_start: Option<&str>) {
        if self.get_i64("submission_id") != Some(submission_id) {
            self.data.insert("staged".into(), json!({}));
        }
        self.data.insert("submission_id".into(), json!(submission_id));
        self.data.insert("week_ending".into(), json!(week_ending));
        self.data.insert("week_start".into(), json!(week_start));
        self.modified = true;
    }

    /// A pinned id, or a usage error telling the user how to pin it.
    pub fn require(&self, key: &str) -> Result<i64> {
        if let Some(v) = self.get_i64(key) {
            return Ok(v);
        }
        let hint = match key {
            "project_id" => "`project use <id>`",
            "submission_id" => "`timecard use <id>`",
            k => k,
        };
        Err(WbError::usage(format!(
            "No {} selected. Run {hint} first (or pass it as an option).",
            key.replace("_id", "")
        )))
    }

    // staging -------------------------------------------------------------

    pub fn stage(&mut self, day: Value) {
        let date = day["date"].as_str().unwrap_or("").to_string();
        let staged = self.data.entry("staged").or_insert_with(|| json!({}));
        if !staged.is_object() {
            *staged = json!({});
        }
        staged.as_object_mut().unwrap().insert(date, day);
        self.modified = true;
    }

    pub fn unstage(&mut self, date: Option<&str>) {
        match date {
            Some(d) => {
                if let Some(Value::Object(m)) = self.data.get_mut("staged") {
                    m.shift_remove(d);
                }
            }
            None => {
                self.data.insert("staged".into(), json!({}));
            }
        }
        self.modified = true;
    }

    /// Staged days sorted by date.
    pub fn staged(&self) -> Vec<Value> {
        let Some(Value::Object(m)) = self.data.get("staged") else { return vec![] };
        let mut keys: Vec<&String> = m.keys().collect();
        keys.sort();
        keys.into_iter().map(|k| m[k].clone()).collect()
    }

    // config --------------------------------------------------------------

    pub fn get_config(&self, key: &str) -> &Value {
        self.data.get("config").and_then(|c| c.get(key)).unwrap_or(&Value::Null)
    }

    pub fn config_true(&self, key: &str) -> bool {
        self.get_config(key).as_bool().unwrap_or(false)
    }

    /// A config flag from the default session file (`$WRAPBOOK_CLI_HOME` or `~/.config/wrapbook-cli`),
    /// read only. Lets a throwaway `WRAPBOOK_CLI_SESSION` honour the write gates of the real one.
    pub fn default_config_true(&self, key: &str) -> bool {
        let path = state_dir().join("session.json");
        if path == self.path {
            return false; // already covered by config_true
        }
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v["config"][key].as_bool())
            .unwrap_or(false)
    }

    pub fn set_config(&mut self, key: &str, value: Value) {
        let c = self.data.entry("config").or_insert_with(|| json!({}));
        if !c.is_object() {
            *c = json!({});
        }
        c.as_object_mut().unwrap().insert(key.into(), value);
        self.modified = true;
    }

    /// Write under an exclusive flock, mode 0600.
    pub fn save(&mut self) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&self.path)?;
        #[cfg(unix)]
        let fd = {
            use std::os::unix::io::AsRawFd;
            let fd = f.as_raw_fd();
            unsafe { libc::flock(fd, libc::LOCK_EX) };
            fd
        };
        let text = serde_json::to_string_pretty(&Value::Object(self.data.clone()))?;
        let res = (|| -> std::io::Result<()> {
            f.seek(SeekFrom::Start(0))?;
            f.set_len(0)?;
            f.write_all(text.as_bytes())?;
            f.flush()
        })();
        #[cfg(unix)]
        unsafe {
            libc::flock(fd, libc::LOCK_UN);
        }
        res?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        self.modified = false;
        Ok(())
    }
}
