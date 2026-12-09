//! Offline tests for `auth login` plumbing: Chrome discovery per OS, profile dirs, and the failure path.

use std::path::{Path, PathBuf};
use std::process::Command;
use wrapbook_cli::backend::{chrome_candidates, default_profile_dir};

fn env_of<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
}

#[test]
fn macos_candidates() {
    let c = chrome_candidates("macos", env_of(&[("HOME", "/Users/x")]));
    assert_eq!(c[0], PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"));
    assert!(c.contains(&PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium")));
    assert!(c.contains(&PathBuf::from("/Users/x/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")));
    assert!(c.contains(&PathBuf::from("/Users/x/Applications/Chromium.app/Contents/MacOS/Chromium")));
}

#[test]
fn windows_candidates() {
    let c = chrome_candidates(
        "windows",
        env_of(&[("ProgramFiles", "PF"), ("ProgramFiles(x86)", "PF86"), ("LOCALAPPDATA", "LA")]),
    );
    assert_eq!(c.len(), 3);
    for (p, root) in c.iter().zip(["PF", "PF86", "LA"]) {
        assert_eq!(*p, Path::new(root).join("Google").join("Chrome").join("Application").join("chrome.exe"));
    }
}

#[test]
fn linux_candidates() {
    let c = chrome_candidates("linux", env_of(&[("PATH", "/a:/b")]));
    assert_eq!(c[0], PathBuf::from("/a/google-chrome"));
    assert!(c.contains(&PathBuf::from("/b/chromium")));
    assert!(c.contains(&PathBuf::from("/opt/google/chrome/chrome")));
}

#[test]
fn profile_dirs() {
    let h = Path::new("/h");
    assert_eq!(default_profile_dir("linux", h, |_| None), PathBuf::from("/h/.config/wrapbook-chrome"));
    assert_eq!(
        default_profile_dir("macos", h, |_| None),
        PathBuf::from("/h/Library/Application Support/wrapbook-chrome")
    );
    assert_eq!(
        default_profile_dir("windows", h, env_of(&[("LOCALAPPDATA", "LA")])),
        Path::new("LA").join("wrapbook-chrome")
    );
}

#[test]
fn login_fails_cleanly_without_chrome() {
    let tmp = std::env::temp_dir().join(format!("wb-login-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let start = std::time::Instant::now();
    let o = Command::new(env!("CARGO_BIN_EXE_wrapbook-cli"))
        .args(["--json", "auth", "login", "--timeout", "1"])
        .env("WRAPBOOK_CDP_URL", "http://127.0.0.1:9")
        .env("WRAPBOOK_CHROME", "/bin/false")
        .env("DISPLAY", ":99")
        .env("WRAPBOOK_CHROME_PROFILE", tmp.join("profile"))
        .env("WRAPBOOK_CLI_HOME", &tmp)
        .env("WRAPBOOK_CLI_SESSION", tmp.join("session.json"))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(!o.status.success());
    assert!(start.elapsed().as_secs() < 15, "login hung");
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).expect("JSON on stdout");
    assert!(v["error"].is_string() && v["message"].is_string(), "{v}");
}

#[test]
fn chrome_override_to_missing_file_errors() {
    // Run in a child process so the env override does not leak into other tests.
    let o = Command::new(env!("CARGO_BIN_EXE_wrapbook-cli"))
        .args(["--json", "browser", "start", "--headless"])
        .env("WRAPBOOK_CDP_URL", "http://127.0.0.1:9")
        .env("WRAPBOOK_CHROME", "/nonexistent/chrome-xyz")
        .env("WRAPBOOK_CHROME_PROFILE", std::env::temp_dir().join(format!("wb-login2-{}", std::process::id())))
        .output()
        .unwrap();
    assert!(!o.status.success());
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let m = v["message"].as_str().unwrap();
    assert!(m.contains("WRAPBOOK_CHROME") && m.contains("/nonexistent/chrome-xyz"), "{m}");
}

#[test]
fn browser_stop_when_not_running_is_a_noop() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_wrapbook-cli"))
        .args(["--json", "browser", "stop"])
        .env("WRAPBOOK_CDP_URL", "http://127.0.0.1:9")
        .output()
        .unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["stopped"], false);
}
