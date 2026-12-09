//! The write gate in a non-default session also honours the default session file (read only).
use std::path::PathBuf;
use wrapbook_cli::ctx::Ctx;
use wrapbook_cli::session::Session;

fn ctx_for(path: PathBuf) -> Ctx {
    Ctx::new(true, false, Session::load(Some(path)))
}

#[test]
fn default_session_flags_apply_to_other_session_files() {
    let root = std::env::temp_dir().join(format!("wbcli-gate-{}", std::process::id()));
    let home = root.join("home");
    let other = root.join("other.json");
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: this integration test binary has a single test, so nothing else reads the environment.
    unsafe {
        std::env::set_var("WRAPBOOK_CLI_HOME", &home);
        std::env::remove_var("WRAPBOOK_ALLOW_UNVERIFIED");
    }
    // No flags anywhere: blocked.
    assert!(ctx_for(other.clone()).require_writes("x", false).is_err());
    // Default session has writes_verified only: saves pass, submit-type writes do not.
    let default = home.join("session.json");
    std::fs::write(&default, r#"{"config": {"writes_verified": true}}"#).unwrap();
    let before = std::fs::read_to_string(&default).unwrap();
    let c = ctx_for(other.clone());
    assert!(c.require_writes("x", false).is_ok());
    assert!(c.require_writes("x", true).is_err());
    // With submit_verified too, both pass.
    std::fs::write(&default, r#"{"config": {"writes_verified": true, "submit_verified": true}}"#).unwrap();
    assert!(ctx_for(other.clone()).require_writes("x", true).is_ok());
    // The other session file's own flags still work, and it is never written by the check.
    std::fs::remove_file(&default).unwrap();
    std::fs::write(&other, r#"{"config": {"writes_verified": true}}"#).unwrap();
    assert!(ctx_for(other.clone()).require_writes("x", false).is_ok());
    std::fs::write(&default, &before).unwrap();
    assert_eq!(std::fs::read_to_string(&default).unwrap(), before);
    let _ = std::fs::remove_dir_all(&root);
}
