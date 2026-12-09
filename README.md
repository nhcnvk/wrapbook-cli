# wrapbook-cli

A command-line tool for **crew and cast paid through [Wrapbook](https://wrapbook.com)**. It covers the worker side of Wrapbook:
- weekly timecards
- kit/box fees and other allowances
- pay and paystubs
- tax documents
- onboarding paperwork
- sick leave
- contractor invoices

Every command can return JSON, so AI agents can use it too.

> **Unofficial.** Wrapbook has no public worker API. This tool drives *your own* logged-in Wrapbook session in a Chrome window you control, and fills Wrapbook's own web forms. Wrapbook still calculates all hours, overtime, meal penalties and pay. It isn't affiliated with or endorsed by Wrapbook, and it can break whenever Wrapbook changes its web app. Use it at your own risk.

## How it works
- Wrapbook's worker app is server-rendered Rails/Hotwire behind Cloudflare, and Auth0 asks for MFA on every new login, so a plain HTTP client can't hold a session.
- Instead, `wrapbook-cli auth login` opens a **dedicated Chrome profile** with a local DevTools port (`127.0.0.1:9741`). You log in there once.
- The CLI is one Rust binary with a small built-in Chrome DevTools Protocol client that attaches to that Chrome:
  - **Reads** are same-origin `fetch()` calls made from inside the logged-in tab. The password and MFA code are only typed into Wrapbook's own login page (by you in the window, or by `auth login --terminal` from your terminal).
  - **Writes** fill Wrapbook's real form in a background tab, the way a person would. A **dry run**, the default, reads back exactly what would be submitted and closes the tab without saving.

More detail is in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Install
**Download a binary** from the [latest release](https://github.com/nhcnvk/wrapbook-cli/releases/latest). Each file is a single executable with a `.sha256` checksum:

| System | File |
|---|---|
| macOS, Apple Silicon | `wrapbook-cli-macos-arm64` |
| macOS, Intel | `wrapbook-cli-macos-x86_64` |
| Windows | `wrapbook-cli-windows-x86_64.exe` |
| Linux x86_64 (static) | `wrapbook-cli-linux-x86_64` |
| Linux arm64 (static) | `wrapbook-cli-linux-arm64` |

```bash
# macOS / Linux: make it executable and put it on your PATH
chmod +x wrapbook-cli-macos-arm64 && mv wrapbook-cli-macos-arm64 /usr/local/bin/wrapbook-cli
xattr -d com.apple.quarantine /usr/local/bin/wrapbook-cli   # macOS only: the binary isn't signed
```
On Windows, rename it to `wrapbook-cli.exe` and put it in a folder on your PATH; SmartScreen may warn the first time because it isn't signed.

**Or build from source** (Rust 1.88+):
```bash
cargo install --git https://github.com/nhcnvk/wrapbook-cli
```

Either way you need Google Chrome or Chromium installed. There's no Playwright, Python or other runtime dependency: the binary talks to Chrome directly.

## Log in
Three ways, all ending in the same dedicated Chrome session:
```bash
wrapbook-cli auth login               # laptop: opens the Wrapbook Chrome window, waits while you log in (incl. MFA)
wrapbook-cli auth login --terminal    # servers / SSH: type email, password and authenticator code in this terminal
wrapbook-cli auth status              # → Logged in to Wrapbook.
wrapbook-cli auth logout              # ends the Wrapbook and Auth0 sessions
```
- **Window** (`auth login`): starts the dedicated Chrome if needed (use `--display :N` on a headless Linux box with xrdp/VNC), opens a login window if one is needed, and returns once you're logged in (`--timeout SECS`, default 600; `--no-wait` just opens the window). You type everything in Chrome.
- **Terminal** (`auth login --terminal [--email EMAIL] [--no-remember]`): prompts on your terminal for the email (unless `--email`), the password (hidden) and, when Wrapbook asks, the 6-digit code (hidden; up to 3 tries, 2 for the password). It drives Wrapbook's own Auth0 pages in the dedicated Chrome, including stepping past a biometrics prompt with "Try another method" and choosing the authenticator app. It needs a display for Chrome (Wrapbook's Cloudflare blocks headless): on a server start a virtual one, e.g. `Xvfb :99 &`, and pass `--display :99` (keep it running; Chrome closes with it). A captcha or an unrecognised screen stops with a message pointing you back to the window flow.
- **Chat / MCP**: the `login` tool opens the window when the server has a display, otherwise it tells you to run `wrapbook-cli auth login --terminal` on that machine. Then the `login_status` tool confirms. Credentials are never accepted as tool arguments, so never paste them into chat.

`auth login` returns at once if you're already logged in. The lower-level option is `wrapbook-cli browser start` (just launches the Chrome); then log in at app.wrapbook.com in that window. Chrome is found on Linux, macOS and Windows; set `WRAPBOOK_CHROME` to use a specific executable.

**How long the login lasts.** By default the login ticks Wrapbook's "remember this device/browser" and "keep me signed in" options (`--no-remember` skips that), so Wrapbook remembers the device and later logins can skip the code. The dedicated Chrome profile is also set to "continue where you left off", so its session cookies are restored when Chrome restarts: `browser stop` closes Chrome but keeps you logged in. How long that lasts is decided by Wrapbook. `wrapbook-cli auth logout` ends it.

**What the CLI does with your credentials.** They are typed into your terminal and passed only into Wrapbook's own login form in your local Chrome. They are held in memory briefly and wiped, and never stored, logged, or sent anywhere else (not in files, env vars, arguments or MCP tool calls).

## Commands
Put `--json` before any command to get machine-readable output.

**Projects and timecards**
```bash
wrapbook-cli project list [--past]            # current projects with rate and kit rate
wrapbook-cli project use <project_id>         # pin a project for later commands
wrapbook-cli project show                     # timecards: week ending, gross, status
wrapbook-cli project contacts                 # production point of contact
wrapbook-cli week list | week new <start>     # open a timecard for a week (dry run unless --apply)
wrapbook-cli timecard use <timecard_id>       # pin a draft
wrapbook-cli timecard show                    # Wrapbook's computed days, OT, penalties, allowances
wrapbook-cli timecard set-day 2026-11-19 --start 8am --end 7pm --meal 1pm-2pm
wrapbook-cli timecard copy-day 2026-11-19 2026-11-20   # copies the times and the rate
wrapbook-cli timecard rates                   # rates you can pick per day (multi-rate deals)
wrapbook-cli timecard set-day 2026-11-21 --start 8am --end 6pm --rate prep
wrapbook-cli timecard staged
wrapbook-cli timecard save                    # dry run: fills the real form, prints the exact data, saves nothing
wrapbook-cli timecard save --apply            # saves the draft
wrapbook-cli timecard submit [--confirm]      # submit for approval
wrapbook-cli notes list | notes add "text"    # notes to payroll on a timecard
```
`--rate` picks a day's rate on deals with more than one (prep vs shoot, say). It takes an exact rate id or part of the rate's label, case-insensitive, and must match exactly one rate; `timecard rates` lists them. Matching happens at `timecard save` against the live form (an unknown or ambiguous rate is an error that lists the options). Wrapbook defaults every day to the first rate. On a single-rate deal `--rate` works only if it matches that rate. `import crewcall --rate` applies one rate to all imported days. The dry run lists the chosen `rates` per date.

On day-rate deals Wrapbook records worked days only. `timecard save` then marks each staged day worked and doesn't send start/end/meal times, and the dry run says so (`worked_day_only`).

**Kit/box fees and allowances**
```bash
wrapbook-cli kit add --date 2026-11-20 --daily 500 --units 1 --items-file kit.txt --file quote.pdf
wrapbook-cli kit list
wrapbook-cli allowance types                  # what this production enabled
wrapbook-cli allowance form --kind mileage    # the fields Wrapbook asks for
wrapbook-cli allowance add --kind mileage --date 2026-11-18 --miles 42.5 --file log.pdf
wrapbook-cli allowance add --kind expense --date 2026-11-18 --amount 22 --notes Parking --file receipt.pdf
wrapbook-cli allowance add --kind per-diem --date 2026-11-18 --days 2 --amount 30
wrapbook-cli allowance list | allowance show <kind> <id>
```
Allowance kinds:
- `per-diem`, `per-diem-taxable`, `mileage`, `wardrobe`, `wardrobe-cleaning`
- `car`, `cell-phone`, `computer`, `living`, `meal`
- `expense` (Wrapbook's "Other")
- `kit`

How amounts work:
- Mileage takes `--miles` only. Wrapbook applies the production's rate, and the dry run shows Wrapbook's total.
- Mileage needs a mileage log and expenses need a receipt (`--file`).

**Pay and earnings**
```bash
wrapbook-cli status submissions               # every current project's timecards
wrapbook-cli status payments
wrapbook-cli status paystub <payment_id> -o paystub.pdf
wrapbook-cli earnings stub <payment_id>       # earnings lines, taxes, deductions, net
wrapbook-cli earnings summary --year 2026     # by production entity/project; flags ≥ $2,000 kit rentals (W-9/1099-MISC)
wrapbook-cli earnings export --year 2026 -o earnings-2026.csv   # one row per paystub line, for accounting
wrapbook-cli earnings stubs --year 2026 -o paystubs/            # all paystub PDFs
wrapbook-cli export week <timecard_id> --format csv
```
Wrapbook shows no year-to-date figures on paystubs. Year totals are sums of the paystubs, checked against the payments list.

**Tax documents, onboarding, paperwork** (read-only)
```bash
wrapbook-cli tax list                         # W-4 / state / W-9 + year-end W-2, 1099, EITC notices
wrapbook-cli tax download --year 2025 -o tax/
wrapbook-cli tax download --kind withholding -o tax/
wrapbook-cli onboarding status                # per project: onboarding state, I-9, unsigned documents; account to-dos
wrapbook-cli invite list                      # project invites waiting for you
wrapbook-cli invite accept <token|name>       # preview; --apply accepts the invite
wrapbook-cli onboarding flow <wizard_id>      # where an onboarding wizard is: steps, current page, and a table of the step's items
wrapbook-cli onboarding docs <wizard_id> [-o DIR]   # download the PDFs of the documents to sign (GETs only)
wrapbook-cli onboarding confirm-details <wizard_id> [--apply]   # step 1 (personal details) exactly as pre-filled
wrapbook-cli docs list <project_id> | docs download <project_id> -o docs/
wrapbook-cli account show | account notifications | account support-files   # SSN/bank last 4 only
```
Completing onboarding (e-signing, the I-9, W-4 flows) stays in Wrapbook on purpose, because those are legal attestations. `onboarding status` prints the link for anything still pending.

`onboarding status` also reports `wizard_id`, `wizard_step` and `wizard_url` for a project that still has an open onboarding wizard (found through the "Complete onboarding" link on its project card), and uses the wizard URL as `finish_url`. `onboarding flow` lists the Startwork items as `{title, subtitle, kind, optional, status, href, requirement_id}`: `kind` is `federal_withholding`, `state_withholding`, `w9`, `i9`, `sign_document` or `other`; `status` is `done` (Wrapbook shows a check icon), `pending` (any other icon) or null. `onboarding docs` saves each document to sign as `<title>.pdf` so you can read it before signing in Wrapbook. It only issues GET requests, but opening a document page may mark it viewed in Wrapbook.

`onboarding confirm-details` is the one onboarding step the CLI can take. It submits step 1 only, with the fields as Wrapbook pre-filled them, and never edits a field. When Wrapbook requires the worker's own certification checkbox, it refuses and tells you to tick it yourself. It never ticks attestations or e-signs.

**Sick leave, contractor invoices, PCards, agents**
```bash
wrapbook-cli sick-leave show
wrapbook-cli sick-leave request --date 2026-08-27 --hours 2 --project <id>   # dry run
wrapbook-cli invoice list | invoice show <id> | invoice download <id> -o invoice.pdf
wrapbook-cli invoice new <week_start> --project <id>                        # dry run
wrapbook-cli pcard status
wrapbook-cli agent request agent@example.com --project <id>                 # dry run; --apply notifies production
```
On a contractor deal ("Invoice based payment"), the weekly submission *is* your invoice. Add its expenses and kit fees with the allowance commands. Wrapbook gives workers no invoice PDF, so `invoice download` saves the paystub PDFs instead.

**Crew Call import**
```bash
wrapbook-cli import crewcall "Job Report.csv" [--stage] [--rate prep]                   # call/meal/wrap → timecard days
wrapbook-cli import crewcall-mileage "Job Report.csv"                                   # preview the chargeable mileage
wrapbook-cli import crewcall-mileage "Job Report.csv" --check                           # dry-run each in-week day through Wrapbook's mileage form
wrapbook-cli import crewcall-mileage "Job Report.csv" --apply [--file log.pdf]          # add one mileage allowance per in-week day
wrapbook-cli import crewcall-xero "Invoice.csv"                                          # preview days, lunch, overtime, mileage and kit from the Xero invoice export
```
`crewcall-mileage --check` and `--apply` skip days outside the timecard's week and attach a generated, trimmed mileage log (`Date,Day,From,To,Miles` and a total row; no pay or rate info) written to a temp dir and removed afterwards. `--file` replaces it. `--apply` dry-runs every day first, needs `writes_verified`, and stops at the first failure, reporting which days were already saved. `crewcall-xero` is preview-only: the Xero export has no day dates and no meal start/end, so import the job report (`import crewcall --stage`) to stage the days. `--json` gives the structured data.

Run `wrapbook-cli` with no arguments to start an interactive REPL.

## MCP server
`wrapbook-cli mcp` runs an [MCP](https://modelcontextprotocol.io) server, so Claude (Code, Desktop, or a hosted connector) can use Wrapbook through the same code and the same safety gates as the CLI. It exposes 28 tools: 20 read tools (`list_projects`, `timecard`, `payments`, `paystub`, `earnings_summary`, `tax_documents`, `onboarding_status`, ...), 6 write tools (`fill_timecard`, `add_kit_fee`, `add_allowance`, `add_timecard_note`, `request_sick_leave`, `submit_timecard`) and 2 login tools (`login`, `login_status`).

- Reads can never write. Write tools are **dry runs** unless called with `apply=true` (`confirm=true` for `submit_timecard`), and even then the write gates (`writes_verified`, `submit_verified`) apply. The gates are read from the default session file, which the server never writes; `WRAPBOOK_ALLOW_UNVERIFIED` is ignored over MCP.
- Every write runs in a throwaway in-memory session, so your own staged edits and pinned project are never touched.
- Results are the same JSON as `--json`. Errors are tool results shaped `{"error", "message"}` (not protocol errors), with a hint to call `login` when the browser or the login is the problem.
- The server keeps one connection to the Wrapbook Chrome warm between calls and reconnects if it drops. Browser work is serialised.
- `login` starts the Chrome if needed and opens the login window (honours `WRAPBOOK_DISPLAY`); `login_status` says whether it is running and logged in. The password and MFA code are typed by the person in that window, never passed to a tool.

**Claude Code** (stdio):
```bash
claude mcp add wrapbook -- wrapbook-cli mcp
```

**Claude Desktop**, in `claude_desktop_config.json`:
```json
{
  "mcpServers": {
    "wrapbook": {
      "command": "wrapbook-cli",
      "args": ["mcp"],
      "env": { "WRAPBOOK_DISPLAY": ":10" }
    }
  }
}
```
Use the full path to the binary if it isn't on the PATH Claude Desktop sees. `WRAPBOOK_DISPLAY` is only needed on a Linux host where the login window must open on a particular X display. If that display has its own X auth file (a VNC server started with `-auth`), also set `WRAPBOOK_XAUTHORITY` to it; it is used only for that display, so your desktop session's `XAUTHORITY` stays untouched.

**HTTP** (for a gateway or another machine's client):
```bash
wrapbook-cli mcp --http 127.0.0.1:8947 --path /some-long-random-secret/mcp
```
This serves MCP's streamable HTTP transport on exactly the address you give (a bare port means `127.0.0.1`; nothing else is bound). There is no authentication of its own: keep it on localhost or a private network and put an authenticating proxy in front, and treat `--path` as a secret (you can pass it as `WRAPBOOK_MCP_PATH` instead, e.g. from a systemd `EnvironmentFile`, so it doesn't show up in `ps`). Requests whose `Host` header isn't `localhost`, `127.0.0.1`, `::1` or the bind address get a 403; add others, such as the name a container uses to reach the host, with `--allowed-host host.docker.internal:8947` (repeatable).

## Safety model
- `set-day`, `copy-day`, `clear-day` and `import --stage` only change local state, stored in `~/.config/wrapbook-cli/session.json` (override the directory with `WRAPBOOK_CLI_HOME`, the file with `WRAPBOOK_CLI_SESSION`).
- Every command that writes to Wrapbook is a **dry run** unless you pass `--apply`, and `timecard submit` needs `--confirm`. The global `--dry-run` flag overrides both.
- **Writes are blocked until you've verified them.** The write path has been exercised only up to the final click, so every `--apply` and `--confirm` is refused until you check one real save. Do it once:
  1. Stage the days, then run `timecard save` and read the dry run.
  2. Run `WRAPBOOK_ALLOW_UNVERIFIED=1 wrapbook-cli timecard save --apply`, then check it in Wrapbook.
  3. Run `wrapbook-cli config set writes_verified true`.
- When `WRAPBOOK_CLI_SESSION` points at another file, the gates also honour `writes_verified` and `submit_verified` from the default session file (read only; the CLI never writes those flags itself).
- Saves wait for Wrapbook's answer to the form request, not for a page navigation (Wrapbook updates the page in place). A 2xx/3xx is success; a 4xx (validation) is reported with the form's error text; a real timeout says the save may or may not have gone through, and nothing is retried after the click.
- **Submitting has its own switch.** `timecard submit --confirm` and `agent request --apply` send something to the production, so they also need `config set submit_verified true`. Turn it on after you've watched one submit dry run (`timecard submit` without `--confirm`) on a filled draft.
- Profile, bank, tax-withholding and notification settings are read-only. SSN and bank numbers are masked to the last 4 digits.

## Using it from an AI agent
A Claude Code / Agent Skills skill ships in [`skills/wrapbook-cli/SKILL.md`](skills/wrapbook-cli/SKILL.md):
```bash
mkdir -p ~/.claude/skills/wrapbook-cli && cp skills/wrapbook-cli/SKILL.md ~/.claude/skills/wrapbook-cli/
```
Errors come back as `{"error": "...", "message": "..."}` with a non-zero exit. Exit code 2 means a usage or safety-gate problem.

## Tests
```bash
cargo test                                                      # offline: synthetic fixtures, no browser
cargo test --test live -- --ignored --test-threads=1            # live: your logged-in account, dry runs only, never saves
cargo test --test mcp -- --ignored                              # live MCP check over stdio: list_projects + login_status (read-only)
```
Live tests find their targets on your own account: a draft timecard, paid timecards, a kit fee and so on. Override any of them with `WRAPBOOK_TEST_*` variables (listed at the top of `tests/live.rs`). Every dry-run test re-reads the draft afterwards and asserts nothing changed. They never pass `--apply` or `--confirm`, and they use a fresh temp dir as the CLI's state. See [docs/TESTING.md](docs/TESTING.md).

## Not supported
- Overnight wraps. The CLI warns about them, and Wrapbook's handling is unverified.
- Editing or deleting allowances.
- Editing a submitted timecard. Your coordinator has to reject it first.
- The production/admin side of Wrapbook.
