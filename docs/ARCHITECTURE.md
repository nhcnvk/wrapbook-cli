# Architecture

## Why a browser
Wrapbook (app.wrapbook.com) has no public worker API. The worker app is server-rendered **Rails + Hotwire** (Turbo frames, Stimulus controllers, flatpickr time pickers). Writes are ordinary Rails form posts with an `authenticity_token`.

Three things rule out a plain HTTP client:
- **Cloudflare bot management** challenges non-browser TLS fingerprints.
- **Auth0** sends you through MFA on every new authorization.
- The app session cookie (`_wrapbook_session`) is a browser-memory **session cookie**, so copies read from Chrome's cookie database are stale.

So the backend is a **dedicated Chrome profile** (`~/.config/wrapbook-chrome`, override with `WRAPBOOK_CHROME_PROFILE`) started with a DevTools port (`WRAPBOOK_CDP_URL`, default `http://127.0.0.1:9741`). The user logs in there once, and the CLI attaches with its own small CDP client (`src/cdp.rs`, one websocket to the browser endpoint, no Playwright):
- **Reads** go through `Wrapbook::get_html(path, frame)` / `get_bytes(path)`. Each is a same-origin `fetch()` run inside a tab the connection owns. Modal or drawer content is requested with the `Turbo-Frame` header, and PDF downloads follow Wrapbook's redirects to signed storage URLs.
- **Writes** go through `Wrapbook::tab(path)`, which returns a `Tab`. It opens the real form in a background tab and fills it through the page's own JavaScript (`el._flatpickr.setDate(...)`, so Stimulus marks rows dirty and computes totals), then does one of two things:
  - **dry run:** returns `new FormData(form)`
  - **`apply`:** clicks the form's real Save/Submit button and waits for the response

  `Tab` closes its page on drop, so a failed command never leaves tabs behind.

Wrapbook is the source of truth. The CLI never computes pay: it shows Wrapbook's numbers.

## Layout
```
src/
  main.rs               thin: calls cli::run
  lib.rs                the library the binary and the tests use
  cdp.rs                synchronous Chrome DevTools Protocol client: attach to tabs (flatten sessions), buffered events, network idle
  backend.rs            Wrapbook (connection, get_html/get_bytes, status) and Tab (fill, select, check, click, upload, wait for response);
                        Chrome discovery per OS (chrome_candidates, WRAPBOOK_CHROME), per-OS profile dir, `browser start`,
                        open_login_window (foreground window for `auth login`; the CLI never touches credentials)
  html.rs               BeautifulSoup-like layer over `scraper` (txt, lines, find/select, parent/next walks) so parsers read like the old ones
  ctx.rs                Ctx: --json/--dry-run, the session, the lazy Chrome connection, emit()/table/money helpers, the write gates
  session.rs            pinned project/timecard, staged day edits and settings, in session.json
  cli.rs                clap tree: GROUPS (names + help), browser/auth (status, login: start Chrome, open window, poll status every 3 s)/config, run(), run_matches()
  repl.rs               interactive prompt
  mcp/                  `wrapbook-cli mcp`: MCP server (rmcp) over stdio or streamable HTTP
    mod.rs              clap `mcp` command, ServerHandler, transports, error -> {"error","message"} results
    tools.rs            the 28 tools: names, descriptions, JSON schemas, argument validation -> Plan (no I/O)
    runner.rs           runs a Plan's command lines in-process against one warm Wrapbook connection
  login/mod.rs          login_status / login (start Chrome, open the login window); the seam for a future login link
  error.rs              WbError (kind, message, usage flag -> exit code 2)
  commands/             clap command definitions and handlers; they call core/* and print through ctx.emit
    mod.rs              MODULES: the (commands, dispatch) pair of each module
    core.rs             project, week, timecard, kit, status, import, export, tax, docs, notes
    allowances.rs       allowance types/add/list/show/form, import crewcall-mileage
    earnings.rs account.rs invoices.rs invites.rs onboarding.rs
    debug.rs            hidden `debug` group: run one pure parser on a file (parity tooling)
  core/                 page parsers (pure functions over HTML) and domain logic (thin fetchers)
    parse.rs            projects, dashboards, timecards, forms, payments, tax and documents pages
    timecard.rs         time parsing/validation -> flatpickr "h:iK" values
    kit.rs allowances.rs   kit/box fee and other allowance validation, form parsers, views
    writes.rs           the form-filling write paths: timecard save, kit fee, submit discovery, new week
    projects.rs status.rs documents.rs earnings.rs account.rs invoices.rs invites.rs onboarding.rs importers.rs
tests/                  offline tests (mcp.rs drives the server over stdio) on synthetic fixtures, plus live.rs (see TESTING.md)
tools/                  parity tooling against the Python version (see TESTING.md)
skills/wrapbook-cli/    agent skill
```

## How commands register
Group names and their help text live in `cli::GROUPS`. Each file under `commands/` exposes two functions, and `commands/mod.rs` lists them in `MODULES`:
- `commands() -> Vec<(&'static str, Command)>` returns `(group, subcommand)` pairs, for example `("allowance", Command::new("add"))`. `cli::build()` attaches each one to its group.
- `dispatch(ctx, group, sub, matches) -> Option<Result<()>>` runs a command, or returns `None` if it isn't that module's. `run_matches` tries the built-in `browser`/`auth`/`config` commands, then each module in turn.

A handler gets a `Ctx`, reads its arguments with `arg_str`/`arg_i64`/..., calls into `core`, and prints with `ctx.emit(&value, |v| human output)`: JSON with `--json`, otherwise the closure. Errors are `WbError`s; `main` prints them as `{"error", "message"}` with `--json` and exits 1, or 2 for usage and safety-gate errors. To add a command, put `Command::new(...)` in `commands()` and a match arm in `dispatch()`.

## The write path
Every command that writes to Wrapbook follows the same flow:
1. Validate locally (times, amounts, dates inside the week). Staged day edits (`set-day`, `copy-day`, `import --stage`) live only in `session.json`.
2. Open the real form in a tab (`core/writes.rs` or the command's own filler), fill it with Wrapbook's own JavaScript, and read back `FormData`.
3. **Dry run** (the default, and always with the global `--dry-run`): return the form data with `"applied": false` and close the tab. Nothing is saved, and the staged edits are kept.
4. **Apply** is reached only through the gates in `Ctx`: `ctx.apply(flag)` is `--apply` without `--dry-run`, and `ctx.require_writes(...)` refuses unless `writes_verified` is set in the session config (or `WRAPBOOK_ALLOW_UNVERIFIED=1`). Anything that sends something to the production (`timecard submit --confirm`, `agent request --apply`) also needs `submit_verified`. Only then does the tab click Save/Submit.
5. After a save, the command checks that Wrapbook actually settled (the form's response or the page it lands on) and fails otherwise.

Day-rate deals keep a day's time inputs disabled, so `timecard save` marks the day worked (Wrapbook's own checkbox handler) and lists the date in `worked_day_only` instead of sending times. `onboarding confirm-details` follows the same flow, but refuses when Next stays disabled because the worker's certification checkbox is unticked. It never ticks it.

`onboarding status` detects an open wizard from the `/u/projects/<pid>/onboard` link on the project card (only those projects are probed) and follows the redirect with a GET to learn the wizard id and step. `onboarding flow` parses the Startwork `documents-card` links (`core/onboarding.rs::parse_items`; a `check` icon means done, another icon means pending). `onboarding docs` GETs each acknowledgement page, reads the `data-file` attribute and downloads the PDF with `get_bytes`. It never posts, clicks, signs or ticks anything; opening a document page may mark it viewed in Wrapbook.

## Wrapbook worker routes used (all under `/u`)
| Area | Route (GET unless noted) |
|---|---|
| Projects | `/u/projects` (cards + past projects table), `/u/projects/<pid>/details` (submissions table) |
| Timecard | `/u/projects/<pid>/submissions/<sid>` (read), `/edit` (draft form → PATCH `/u/projects/<pid>/submissions/<sid>`, nested `payables_submission[shifts_attributes][i][...]`) |
| New week | `/u/projects/<pid>/submissions/new` (modal → POST `/u/projects/<pid>/submissions`, `start_date`) |
| Allowances | `/u/projects/<pid>/<kind>/new?date=&payables_submission_id=&start_date=` → POST `/u/projects/<pid>/<kind>`. Kinds: `kit-rentals`, `mileages`, `meal-per-diems`, `wardrobes`, `car-allowances`, `cell-phone-allowances`, `computer-allowances`, `living-allowances`, `meal-allowances`, `expenses`. Read view: `/u/projects/<pid>/<kind>/<id>` |
| Notes | `/u/projects/<pid>/submissions/<sid>/notes` (list); new note posts `payables_note[body]` |
| Payments | `/u/worker/payments?page=N`, `/u/projects/<pid>/payments`, `/u/worker/worker_payments/<id>/paystub(.pdf)` |
| Tax | `/u/worker/tax-documents?tab=tax_withholdings` and `?tab=tax_forms`; `/u/worker/tax-documents/<id>` (PDF redirect) |
| Paperwork | `/u/projects/<pid>/documents` (I-9 status, startwork documents → `/startwork/<id>.pdf`) |
| Account | `/u/worker`, `/user`, `/user/subscriptions`, `/u/files/uploads` |
| Sick leave | `/u/worker/paid-time-off`; request form `/u/projects/<pid>/paid-time-off/new` → POST `/u/projects/<pid>/paid-time-off` |
| Agent | `/u/projects/<pid>/representation_request/new` → POST `representation_request[agent_email]` |

## MCP server
`wrapbook-cli mcp` is a second front end on the same commands, not a second implementation (`src/mcp/`).

- **Tools -> command lines.** `tools::all()` is the catalogue. A tool's `plan` function validates its arguments (the `_id` / `_date` / `_text` rules of the original Python connector) and returns a `Plan`: a list of ordinary CLI command lines such as `["timecard", "show", "9", "--project", "7"]`, a mode, and a timeout. Planning does no I/O, so `tests/mcp.rs` can check that every plan parses with the real clap tree (`cli::build()`).
- **In-process execution.** `Runner::run_steps` parses each line with `cli::build()` and dispatches it through `cli::run_matches`, exactly like `main`. `Ctx` has three small hooks for this: `capture_output()` makes `emit` store the JSON instead of printing it, `keep_connection` stops `disconnect()` from closing Chrome after each command, and `env_gate_override = false` makes the write gate ignore `WRAPBOOK_ALLOW_UNVERIFIED`. The result of a tool is the last emitted JSON value, i.e. what `--json` prints.
- **Warm connection.** The `Runner` owns one `Option<Wrapbook>` behind a mutex (so browser work is serialised, across HTTP sessions too). Before each call it pings the anchor tab; a dead connection is dropped and rebuilt. A read that still fails with a non-login, non-usage error is retried once on a fresh connection; writes are never retried. Tool calls run in `spawn_blocking` because the CLI core is synchronous; the async side only adds a per-tool timeout.
- **Reads vs writes.** Reads run with `dry_run = true` (the global `--dry-run`). Writes run with it off, so a command's own `--apply` / `--confirm` takes effect, but the `Session` is a throwaway: it is loaded from a path nothing creates and never saved, so nothing staged or pinned leaks in or out. The write gates still read `writes_verified` / `submit_verified` from the default session file via `Session::default_config_true`, read only. `fill_timecard` is the same step list as the CLI: `timecard set-day` / `clear-day` per day (staging, with `--rate`), then `timecard save [--apply]`, all in one throwaway session; it stops at the first error.
- **Errors.** A `WbError` becomes `{"error": kind, "message": ...}` as a tool result with `isError: true`. `AuthError` / `BrowserNotRunning` get a hint to call `login` or run `wrapbook-cli auth login`. Only an unknown tool name is a protocol error. Output longer than 60,000 bytes is cut with `[truncated]`.
- **stdio safety.** On Unix the protocol writes to a private duplicate of stdout, and fd 1 is pointed at stderr, so a stray `println!` in command code cannot corrupt the stream.
- **HTTP.** `rmcp`'s `StreamableHttpService` is mounted under `--path` in an `axum` router and bound to exactly the `--http` address. `Host` validation is on (loopback names plus the bind address plus `--allowed-host`). The path is never logged.
- **Login.** `login` and `login_status` live in `src/login/`. They take no arguments and never see credentials: the person logs in, MFA included, in the Chrome window. `login::start` is the single place that decides how the person reaches the login page, so a one-time login link can replace it without touching the tool plumbing.

## Local state
`src/session.rs` stores the pinned project and timecard, staged day edits and settings in `~/.config/wrapbook-cli/session.json` (override with `WRAPBOOK_CLI_HOME` / `WRAPBOOK_CLI_SESSION`). The file is mode 0600 and flock-protected. One-shot commands auto-save it, and `--dry-run` skips the save.

## Rules the code follows
1. Never compute pay locally.
2. Every write is a dry run unless `--apply` (or `--confirm` for submit). All writes are refused until `writes_verified` is set.
3. Never handle the user's password or MFA.
4. Profile, bank, tax-withholding and notification settings are read-only. SSN and bank numbers are masked to the last 4 digits, and DOB is dropped.
5. Onboarding attestations (e-signatures, I-9, W-4, the worker's certification checkbox) are never automated.

## Parity tooling
The Rust version is a port of a Python one (git tag `v1-python`). Two scripts under `tools/` compare the two, and need that checkout (see TESTING.md):
- `tools/parity.py` runs the Python parsers and the Rust ones on the same HTML/CSV and diffs the JSON. The Rust side is the hidden `wrapbook-cli debug parse <parser> <file>` (parsers are registered in `commands/debug.rs` under their Python names; `debug parsers` lists them). `tests/parity.rs` holds the regressions it found.
- `tools/cli_parity.py` compares the Python Click tree with the Rust clap tree (`wrapbook-cli debug commands`): missing commands and differing options, defaults and choices.
