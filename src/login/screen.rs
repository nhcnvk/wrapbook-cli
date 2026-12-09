//! Recognise which Auth0 / Wrapbook login screen a page is, from a DOM snapshot.
//!
//! Selector- and text-based and deliberately tolerant: the classifier never looks at one exact path
//! order. A [`Snapshot`] is plain data (built in the page by [`SNAPSHOT_JS`]), so the classifier is
//! testable offline. Page text is only ever matched against, never printed.

use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;

pub const LOGIN_HOST: &str = "login.wrapbook.com";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct InputInfo {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub autocomplete: String,
    pub checked: bool,
    pub label: String,
}

/// A clickable thing: button, link, submit input or radio. `i` is its index in the page's own list.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Item {
    pub i: usize,
    pub tag: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub value: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub host: String,
    pub path: String,
    pub inputs: Vec<InputInfo>,
    pub items: Vec<Item>,
    /// Visible error messages (never printed).
    pub errors: Vec<String>,
    pub captcha: bool,
    /// A link or form that starts the Auth0 hand-off (`/auth/auth0`).
    pub auth_trigger: bool,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// Wrapbook's own `/login` page: click through to Auth0.
    StartLogin,
    Identifier,
    Password,
    /// Email and password on one page.
    IdentifierPassword,
    /// A WebAuthn / biometrics challenge; we step past it with "Try another method".
    Webauthn,
    MfaOptions,
    Otp,
    Captcha,
    /// Redirect hops and auto-submitting pages: wait.
    Transition,
    /// Left the login pages.
    LoggedIn,
    Unknown,
}

impl Screen {
    /// Name used in the JSON `steps` (screen names only).
    pub fn step_name(self) -> Option<&'static str> {
        Some(match self {
            Screen::Identifier | Screen::IdentifierPassword => "identifier",
            Screen::Password => "password",
            Screen::Webauthn => "webauthn",
            Screen::MfaOptions => "mfa_options",
            Screen::Otp => "otp",
            _ => return None,
        })
    }
}

/// JS snapshot of the page. Shares its element enumeration with [`PICK_JS`] so indexes agree.
pub const PRELUDE_JS: &str = r#"
const vis = e => !!e.getClientRects().length && getComputedStyle(e).visibility !== 'hidden';
const clean = s => (s || '').replace(/\s+/g, ' ').trim();
const items = () => [...document.querySelectorAll(
    'button, a[href], input[type=submit], input[type=button], [role=button], input[type=radio]')]
  .filter(e => e.type === 'radio' || vis(e));
"#;

pub fn snapshot_js() -> String {
    format!(
        r#"() => {{ {PRELUDE_JS}
  const inputs = [...document.querySelectorAll('input, textarea')].filter(e => e.type !== 'hidden' && vis(e))
    .map(e => ({{name: e.name || '', type: e.type || '', autocomplete: e.autocomplete || '', checked: !!e.checked,
                 label: clean((e.labels && e.labels[0] && e.labels[0].textContent) || e.id || '')}}));
  const its = items().map((e, i) => {{
    let text = clean(e.innerText || e.textContent || '');
    if (e.type === 'radio' || !text) text = clean((e.labels && e.labels[0] && e.labels[0].textContent) || e.value || e.getAttribute('aria-label') || '');
    return {{i, tag: e.tagName.toLowerCase(), type: e.type || '', name: e.name || '',
            value: e.getAttribute('value') || '', text: text.slice(0, 160)}}; }});
  const errors = [...document.querySelectorAll(
      '#error-element-username, #error-element-password, #error-element-code, .ulp-input-error-message, ' +
      '[data-error-code], .ulp-error-info, [role=alert]')]
    .filter(vis).map(e => clean(e.textContent) || e.getAttribute('data-error-code') || 'error').filter(Boolean);
  const captcha = [...document.querySelectorAll('[data-captcha-provider], .ulp-captcha, .ulp-captcha-container')].some(vis)
    || [...document.querySelectorAll('iframe')].some(f => /hcaptcha|recaptcha|arkoselabs|turnstile|challenges\.cloudflare/i.test(f.src || '')
         && vis(f) && !f.closest('.grecaptcha-badge') && f.getBoundingClientRect().height > 40);
  const auth_trigger = !!document.querySelector('form[action*="/auth/auth0"], a[href*="/auth/auth0"]');
  return {{host: location.hostname, path: location.pathname, inputs, items: its, errors, captcha, auth_trigger,
          text: clean(document.body ? document.body.innerText : '').slice(0, 3000)}}; }}"#
    )
}

/// Click item `arg` (an `i` from the snapshot). A radio is selected, then its form is submitted.
pub fn pick_js() -> String {
    format!(
        r#"(i) => {{ {PRELUDE_JS}
  const el = items()[i]; if (!el) return false;
  if (el.type === 'radio') {{
    el.checked = true; el.dispatchEvent(new Event('input', {{bubbles: true}})); el.dispatchEvent(new Event('change', {{bubbles: true}}));
    const f = el.form; if (f) {{ f.requestSubmit(); return true; }} return false; }}
  el.scrollIntoView({{block: 'center'}}); el.click(); return true; }}"#
    )
}

/// Press the form's primary submit (not "Try another method" or other secondary buttons).
pub fn submit_js() -> String {
    format!(
        r#"() => {{ {PRELUDE_JS}
  const skip = b => b.disabled || b.hasAttribute('data-action-button-secondary');
  for (const s of ['button[name=action][value=default]', 'button[type=submit]:not([value^=pick])', 'input[type=submit]', 'button:not([type])'])
    for (const b of document.querySelectorAll(s)) if (vis(b) && !skip(b)) {{ b.click(); return true; }}
  const f = document.querySelector('form'); if (f) {{ f.requestSubmit(); return true; }} return false; }}"#
    )
}

/// Tick (or untick) any "Remember this device/browser" / "Keep me signed in" checkbox on the page.
/// Returns whether such a checkbox exists and now has the wanted state.
pub fn set_remember_js(on: bool) -> String {
    format!(
        r#"() => {{ {PRELUDE_JS}
  let found = false;
  for (const e of document.querySelectorAll('input[type=checkbox]')) {{
    const l = clean((e.labels && e.labels[0] && e.labels[0].textContent) || '');
    if (!/remember|trust|keep me|stay (signed|logged)/i.test(e.name + ' ' + e.id + ' ' + l)) continue;
    if (e.checked !== {on}) e.click();
    found = found || e.checked === {on}; }}
  return found; }}"#
    )
}

/// Click Wrapbook's own "Log in" button/link that starts the Auth0 hand-off.
pub const START_LOGIN_JS: &str = "() => { const f = document.querySelector('form[action*=\"/auth/auth0\"]'); \
    if (f) { f.requestSubmit ? f.requestSubmit() : f.submit(); return true; } \
    const a = document.querySelector('a[href*=\"/auth/auth0\"]'); if (a) { a.click(); return true; } return false; }";

static ANOTHER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)try another|another method|other method|different method|use another|another way|other options").unwrap()
});
static DENY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)webauthn|biometric|passkey|security key|fingerprint|face id|touch id|sms|text message|phone|e-?mail|recovery|voice|push|guardian|notification").unwrap()
});
static AUTHENTICATOR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)authenticator|one-time|\botp\b|totp|verification app|code from").unwrap());

fn is_action(it: &Item) -> bool {
    matches!(it.tag.as_str(), "button" | "input" | "a") || it.kind == "radio"
}

/// The "Try another method" control, by text.
pub fn pick_try_another(items: &[Item]) -> Option<usize> {
    items
        .iter()
        .find(|it| is_action(it) && (ANOTHER_RE.is_match(&it.text) || it.value == "pick-authenticator"))
        .map(|it| it.i)
}

/// The authenticator-app (TOTP) choice on the factor list. Biometrics/SMS/email/etc. are never chosen.
pub fn pick_authenticator(items: &[Item]) -> Option<usize> {
    let score = |it: &Item| -> i32 {
        if !is_action(it) || ANOTHER_RE.is_match(&it.text) {
            return 0;
        }
        let v = it.value.to_lowercase();
        let mut s = 0;
        if v.contains("otp") || v.contains("totp") {
            s += 3;
        }
        if AUTHENTICATOR_RE.is_match(&it.text) {
            s += 3;
        }
        if DENY_RE.is_match(&it.text) || v.contains("webauthn") {
            s -= 10;
        }
        s
    };
    items.iter().map(|it| (score(it), it.i)).filter(|(s, _)| *s > 0).max_by_key(|(s, _)| *s).map(|(_, i)| i)
}

fn is_auth_path(p: &str) -> bool {
    p == "/login"
        || ["/login/", "/auth", "/u/login", "/u/mfa", "/authorize", "/callback", "/continue"].iter().any(|x| p.starts_with(x))
}

fn is_transition_path(p: &str) -> bool {
    p.contains("detect-browser-capabilities")
        || ["/auth", "/authorize", "/callback", "/continue"].iter().any(|x| p.starts_with(x))
}

pub fn classify(s: &Snapshot) -> Screen {
    let on_login_host = s.host == LOGIN_HOST;
    if !on_login_host && !is_auth_path(&s.path) {
        return Screen::LoggedIn;
    }
    if s.captcha {
        return Screen::Captcha;
    }
    let has = |n: &str| s.inputs.iter().any(|i| i.name == n);
    let path = s.path.as_str();
    let code_input = has("code") || s.inputs.iter().any(|i| i.autocomplete == "one-time-code");
    if path.contains("webauthn") && !code_input {
        return Screen::Webauthn;
    }
    if code_input && !path.contains("recovery") {
        return Screen::Otp;
    }
    let username = has("username") || s.inputs.iter().any(|i| i.kind == "email");
    let password = has("password") || s.inputs.iter().any(|i| i.kind == "password");
    match (username, password) {
        (true, true) => return Screen::IdentifierPassword,
        (false, true) => return Screen::Password,
        (true, false) => return Screen::Identifier,
        _ => {}
    }
    let factor_buttons = s.items.iter().filter(|it| it.name == "action" || it.kind == "radio").count();
    if path.contains("mfa-login-options") || (factor_buttons >= 2 && pick_authenticator(&s.items).is_some() && s.inputs.iter().all(|i| i.kind == "radio")) {
        return Screen::MfaOptions;
    }
    if pick_try_another(&s.items).is_some() && s.inputs.iter().all(|i| i.kind == "radio" || i.kind == "checkbox") {
        return Screen::Webauthn;
    }
    if !on_login_host && s.auth_trigger {
        return Screen::StartLogin;
    }
    if is_transition_path(path) {
        return Screen::Transition;
    }
    Screen::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(name: &str, kind: &str) -> InputInfo {
        InputInfo { name: name.into(), kind: kind.into(), ..Default::default() }
    }
    fn item(i: usize, tag: &str, name: &str, value: &str, text: &str) -> Item {
        Item { i, tag: tag.into(), name: name.into(), value: value.into(), text: text.into(), ..Default::default() }
    }
    fn snap(host: &str, path: &str) -> Snapshot {
        Snapshot { host: host.into(), path: path.into(), ..Default::default() }
    }

    #[test]
    fn app_pages_are_logged_in() {
        assert_eq!(classify(&snap("app.wrapbook.com", "/u/projects")), Screen::LoggedIn);
    }

    #[test]
    fn identifier_and_password_pages() {
        let mut s = snap(LOGIN_HOST, "/u/login/identifier");
        s.inputs = vec![input("username", "text")];
        assert_eq!(classify(&s), Screen::Identifier);
        s.path = "/u/login/password".into();
        s.inputs = vec![input("password", "password")];
        assert_eq!(classify(&s), Screen::Password);
        s.inputs = vec![input("username", "text"), input("password", "password")];
        assert_eq!(classify(&s), Screen::IdentifierPassword);
    }

    #[test]
    fn webauthn_challenge_and_options() {
        let mut s = snap(LOGIN_HOST, "/u/mfa-webauthn-platform-challenge");
        s.items = vec![item(0, "button", "action", "default", "Use biometrics"), item(1, "button", "action", "pick-authenticator", "Try another method")];
        assert_eq!(classify(&s), Screen::Webauthn);
        assert_eq!(pick_try_another(&s.items), Some(1));
        // path-independent: the same page on an unexpected path still reads as a challenge
        s.path = "/u/something-new".into();
        assert_eq!(classify(&s), Screen::Webauthn);

        let mut o = snap(LOGIN_HOST, "/u/mfa-login-options");
        o.items = vec![
            item(0, "button", "action", "webauthn-platform|1", "Biometrics"),
            item(1, "button", "action", "otp|2", "Google Authenticator or similar"),
        ];
        assert_eq!(classify(&o), Screen::MfaOptions);
        assert_eq!(pick_authenticator(&o.items), Some(1));
        o.path = "/u/else".into();
        assert_eq!(classify(&o), Screen::MfaOptions);
    }

    #[test]
    fn authenticator_choice_never_picks_other_factors() {
        let items = vec![
            item(0, "button", "action", "sms|1", "Text message to your phone"),
            item(1, "button", "action", "webauthn-roaming|1", "Security key"),
            item(2, "button", "action", "pick-authenticator", "Try another method"),
        ];
        assert_eq!(pick_authenticator(&items), None);
        let by_value = vec![item(0, "button", "action", "otp|9", "Verification code"), item(1, "button", "action", "webauthn|3", "Biometrics")];
        assert_eq!(pick_authenticator(&by_value), Some(0));
        let radios = vec![
            Item { i: 0, tag: "input".into(), kind: "radio".into(), text: "Authenticator app".into(), ..Default::default() },
            Item { i: 1, tag: "input".into(), kind: "radio".into(), text: "Passkey".into(), ..Default::default() },
        ];
        assert_eq!(pick_authenticator(&radios), Some(0));
    }

    #[test]
    fn otp_page_beats_its_try_another_button() {
        let mut s = snap(LOGIN_HOST, "/u/mfa-otp-challenge");
        s.inputs = vec![input("code", "text"), input("rememberBrowser", "checkbox")];
        s.items = vec![item(0, "button", "action", "default", "Continue"), item(1, "button", "action", "pick-authenticator", "Try another method")];
        assert_eq!(classify(&s), Screen::Otp);
        s.path = "/u/mfa-recovery-code-challenge".into();
        assert_eq!(classify(&s), Screen::Unknown);
    }

    #[test]
    fn captcha_stops_everything() {
        let mut s = snap(LOGIN_HOST, "/u/login/identifier");
        s.inputs = vec![input("username", "text")];
        s.captcha = true;
        assert_eq!(classify(&s), Screen::Captcha);
    }

    #[test]
    fn hops_and_start_page() {
        assert_eq!(classify(&snap(LOGIN_HOST, "/u/mfa-detect-browser-capabilities")), Screen::Transition);
        assert_eq!(classify(&snap("app.wrapbook.com", "/auth/auth0/callback")), Screen::Transition);
        let mut s = snap("app.wrapbook.com", "/login");
        s.auth_trigger = true;
        assert_eq!(classify(&s), Screen::StartLogin);
        assert_eq!(classify(&snap(LOGIN_HOST, "/u/enroll/passkey")), Screen::Unknown);
    }
}
