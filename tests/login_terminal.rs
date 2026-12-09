//! Terminal login against a local fake Auth0, driven through a throwaway headless Chrome.
//! `#[ignore]`d (needs Chrome): run with `cargo test --test login_terminal -- --ignored`.

use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server};
use wrapbook_cli::backend::{Wrapbook, find_chrome};
use wrapbook_cli::login::terminal::{Credentials, Opts, drive};
use zeroize::Zeroizing;

const GOOD_PW: &str = "correct-horse-9";
const GOOD_CODE: &str = "123456";

#[derive(Default, Clone)]
struct Fake {
    webauthn_first: bool,
    captcha: bool,
    state: Arc<Mutex<State>>,
}
#[derive(Default)]
struct State {
    logged_in: bool,
    pw_posts: u32,
    code_posts: u32,
    remember_seen: Vec<bool>,
    webauthn_picked: bool,
}

fn html(body: &str) -> String {
    format!("<!doctype html><html><body>{body}</body></html>")
}
fn redirect(to: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string("").with_status_code(302).with_header(Header::from_bytes("Location", to).unwrap())
}
fn page(body: String, status: u16) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(html(&body)).with_status_code(status).with_header(Header::from_bytes("Content-Type", "text/html").unwrap())
}
fn form(action: &str, inner: &str) -> String {
    format!("<form method=post action='{action}'>{inner}</form>")
}
const SUBMIT: &str = "<button type=submit name=action value=default>Continue</button>";
const ANOTHER: &str = "<button type=submit name=action value=pick-authenticator data-action-button-secondary=true>Try another method</button>";

fn handle(fake: &Fake, mut req: Request) {
    let url = req.url().to_string();
    let path = url.split('?').next().unwrap().to_string();
    let mut body = String::new();
    let _ = req.as_reader().read_to_string(&mut body);
    let f: HashMap<String, String> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
    let post = *req.method() == Method::Post;
    let mut st = fake.state.lock().unwrap();
    let resp = match (path.as_str(), post) {
        ("/u/projects", _) if st.logged_in => page("<h1>Projects</h1>".into(), 200),
        ("/u/projects", _) => redirect("/login"),
        ("/login", _) => page(form("/auth/auth0", "<button type=submit>Log in</button>"), 200),
        ("/auth/auth0", true) => redirect("/u/login/identifier"),
        ("/u/login/identifier", false) => {
            let cap = if fake.captcha {
                "<div data-captcha-provider='auth0_v2'><iframe src='/hcaptcha-frame' style='width:300px;height:90px'></iframe></div>"
            } else {
                ""
            };
            page(form("/u/login/identifier", &format!("<input name=username type=text>{cap}<label><input type=checkbox name=remember>Keep me signed in</label>{SUBMIT}")), 200)
        }
        ("/hcaptcha-frame", _) => page("captcha".into(), 200),
        ("/u/login/identifier", true) => redirect("/u/login/password"),
        ("/u/login/password", false) => page(form("/u/login/password", &format!("<input name=password type=password>{SUBMIT}")), 200),
        ("/u/login/password", true) => {
            st.pw_posts += 1;
            if f.get("password").map(String::as_str) == Some(GOOD_PW) {
                redirect("/u/mfa-detect-browser-capabilities")
            } else {
                page(form("/u/login/password", &format!("<input name=password type=password><span id=error-element-password class=ulp-input-error-message>Wrong email or password</span>{SUBMIT}")), 400)
            }
        }
        ("/u/mfa-detect-browser-capabilities", false) => page("<form method=post><input type=hidden name=x value=1></form><script>document.forms[0].submit()</script>".into(), 200),
        ("/u/mfa-detect-browser-capabilities", true) => {
            redirect(if fake.webauthn_first { "/u/mfa-webauthn-platform-challenge" } else { "/u/mfa-otp-challenge" })
        }
        ("/u/mfa-webauthn-platform-challenge", false) => page(
            form("/u/mfa-webauthn-platform-challenge", &format!("<p>Use biometrics to verify</p>{SUBMIT}{ANOTHER}")),
            200,
        ),
        ("/u/mfa-webauthn-platform-challenge", true) => {
            if f.get("action").map(String::as_str) == Some("pick-authenticator") {
                st.webauthn_picked = true;
                redirect("/u/mfa-login-options")
            } else {
                redirect("/u/mfa-webauthn-platform-challenge")
            }
        }
        ("/u/mfa-login-options", false) => page(
            form(
                "/u/mfa-login-options",
                "<button type=submit name=action value='webauthn-platform|1'>Biometrics</button>\
                 <button type=submit name=action value='otp|2'>Google Authenticator or similar</button>",
            ),
            200,
        ),
        ("/u/mfa-login-options", true) => {
            if f.get("action").map(|a| a.starts_with("otp")).unwrap_or(false) {
                redirect("/u/mfa-otp-challenge")
            } else {
                redirect("/u/mfa-webauthn-platform-challenge")
            }
        }
        ("/u/mfa-otp-challenge", false) => page(
            form("/u/mfa-otp-challenge", &format!("<input name=code type=text autocomplete=one-time-code><label><input type=checkbox name=rememberBrowser value=true>Remember this browser for 30 days</label>{SUBMIT}{ANOTHER}")),
            200,
        ),
        ("/u/mfa-otp-challenge", true) => {
            st.code_posts += 1;
            st.remember_seen.push(f.contains_key("rememberBrowser"));
            if f.get("code").map(String::as_str) == Some(GOOD_CODE) {
                st.logged_in = true;
                redirect("/u/projects")
            } else {
                page(form("/u/mfa-otp-challenge", &format!("<input name=code type=text><span id=error-element-code class=ulp-input-error-message>Invalid code</span>{SUBMIT}")), 400)
            }
        }
        _ => Response::from_string("nope").with_status_code(404),
    };
    drop(st);
    let _ = req.respond(resp);
}

fn serve(fake: Fake) -> String {
    let server = Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.server_addr().to_ip().unwrap());
    std::thread::spawn(move || {
        for req in server.incoming_requests() {
            handle(&fake, req);
        }
    });
    base
}

struct Chrome {
    child: Child,
    cdp: String,
    _dir: tempfile::TempDir,
}
impl Drop for Chrome {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
#[allow(clippy::zombie_processes)] // reaped by Chrome::drop
fn chrome() -> Chrome {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let dir = tempfile::tempdir().unwrap();
    let child = Command::new(find_chrome().expect("Chrome installed"))
        .arg(format!("--user-data-dir={}", dir.path().display()))
        .arg(format!("--remote-debugging-port={port}"))
        .args(["--headless=new", "--no-first-run", "--no-sandbox", "--disable-gpu", "about:blank"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let cdp = format!("http://127.0.0.1:{port}");
    for _ in 0..60 {
        if wrapbook_cli::cdp::http_get_json(&cdp, "/json/version", Duration::from_secs(1)).is_some() {
            return Chrome { child, cdp, _dir: dir };
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    panic!("Chrome did not start");
}

struct Script {
    passwords: Vec<&'static str>,
    codes: Vec<&'static str>,
    asked: Vec<&'static str>,
    notices: Vec<String>,
}
impl Script {
    fn new(passwords: &[&'static str], codes: &[&'static str]) -> Script {
        Script { passwords: passwords.to_vec(), codes: codes.to_vec(), asked: vec![], notices: vec![] }
    }
}
impl Credentials for Script {
    fn email(&mut self, _: bool) -> wrapbook_cli::error::Result<String> {
        self.asked.push("email");
        Ok("worker@example.com".into())
    }
    fn password(&mut self, _: bool) -> wrapbook_cli::error::Result<Zeroizing<String>> {
        self.asked.push("password");
        Ok(Zeroizing::new(self.passwords.remove(0).to_string()))
    }
    fn code(&mut self, _: bool) -> wrapbook_cli::error::Result<Zeroizing<String>> {
        self.asked.push("code");
        Ok(Zeroizing::new(self.codes.remove(0).to_string()))
    }
    fn notice(&mut self, m: &str) {
        self.notices.push(m.to_string());
    }
}

fn run(fake: Fake, mut creds: Script, remember: bool) -> (wrapbook_cli::error::Result<wrapbook_cli::login::terminal::Outcome>, Script, Arc<Mutex<State>>) {
    let state = fake.state.clone();
    let base = serve(fake);
    let ch = chrome();
    let mut wb = Wrapbook::connect_at(&ch.cdp).unwrap();
    let res = {
        let mut tab = wb.tab_any(&format!("{base}/u/projects"), Duration::from_secs(30)).unwrap();
        drive(&mut tab, &mut creds, &Opts { timeout: Duration::from_secs(90), remember })
    };
    (res, creds, state)
}

#[test]
#[ignore = "needs Chrome"]
fn plain_flow_with_remember_ticked() {
    let (res, creds, st) = run(Fake::default(), Script::new(&[GOOD_PW], &["123 456"]), true);
    let out = res.unwrap();
    assert_eq!(out.steps, ["identifier", "password", "otp"]);
    assert!(out.remembered.contains(&"otp"), "{:?}", out.remembered);
    assert_eq!(creds.asked, ["email", "password", "code"]);
    let st = st.lock().unwrap();
    assert!(st.logged_in);
    assert_eq!(st.remember_seen, [true]);
}

#[test]
#[ignore = "needs Chrome"]
fn webauthn_then_options_then_otp_and_no_remember() {
    let fake = Fake { webauthn_first: true, ..Default::default() };
    let (res, _, st) = run(fake, Script::new(&[GOOD_PW], &[GOOD_CODE]), false);
    let out = res.unwrap();
    assert_eq!(out.steps, ["identifier", "password", "webauthn", "mfa_options", "otp"]);
    assert!(out.remembered.is_empty());
    let st = st.lock().unwrap();
    assert!(st.webauthn_picked && st.logged_in);
    assert_eq!(st.remember_seen, [false]);
}

#[test]
#[ignore = "needs Chrome"]
fn bad_password_then_good() {
    let (res, creds, st) = run(Fake::default(), Script::new(&["wrong-pw-1", GOOD_PW], &[GOOD_CODE]), true);
    res.unwrap();
    assert_eq!(st.lock().unwrap().pw_posts, 2);
    assert!(creds.notices.iter().any(|n| n.contains("did not accept")));
    assert!(creds.notices.iter().all(|n| !n.contains("wrong-pw-1")));
}

#[test]
#[ignore = "needs Chrome"]
fn two_bad_passwords_fail_without_leaking() {
    let (res, _, _) = run(Fake::default(), Script::new(&["wrong-pw-1", "wrong-pw-2"], &[]), true);
    let e = res.unwrap_err();
    assert!(e.message.contains("password"), "{}", e.message);
    for secret in ["wrong-pw-1", "wrong-pw-2", "worker@example.com"] {
        assert!(!e.message.contains(secret));
    }
}

#[test]
#[ignore = "needs Chrome"]
fn bad_code_retries_then_gives_up_after_three() {
    let (res, _, st) = run(Fake::default(), Script::new(&[GOOD_PW], &["000000", "111111", "222222"]), true);
    let e = res.unwrap_err();
    assert!(e.message.contains("code after 3 tries"), "{}", e.message);
    assert_eq!(st.lock().unwrap().code_posts, 3);

    let (res, _, st) = run(Fake::default(), Script::new(&[GOOD_PW], &["000000", GOOD_CODE]), true);
    res.unwrap();
    assert_eq!(st.lock().unwrap().code_posts, 2);
}

#[test]
#[ignore = "needs Chrome"]
fn malformed_codes_are_not_sent() {
    let (res, creds, st) = run(Fake::default(), Script::new(&[GOOD_PW], &["12ab", "99", GOOD_CODE]), true);
    res.unwrap();
    assert_eq!(st.lock().unwrap().code_posts, 1);
    assert_eq!(creds.notices.iter().filter(|n| n.contains("6 digits")).count(), 2);
}

#[test]
#[ignore = "needs Chrome"]
fn captcha_stops_and_points_at_the_window() {
    let fake = Fake { captcha: true, ..Default::default() };
    let (res, creds, _) = run(fake, Script::new(&[GOOD_PW], &[]), true);
    let e = res.unwrap_err();
    assert!(e.message.contains("captcha") && e.message.contains("auth login"), "{}", e.message);
    assert!(creds.asked.is_empty(), "asked for secrets before the captcha check: {:?}", creds.asked);
}
