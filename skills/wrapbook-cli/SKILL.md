---
name: wrapbook-cli
description: >-
  Work with Wrapbook (film/TV production payroll) as the crew member through the user's own logged-in
  session: fill and submit timecards, add kit/box fees (kit rentals), per diem, mileage, wardrobe and other
  allowances/expenses, check timecard status, payments and paystub breakdowns, yearly earnings by production,
  download W-2/1099/W-4 tax documents and start paperwork, check onboarding/I-9 status, paid sick leave,
  timecard notes, contractor invoices, and import a week from Crew Call. Use for "Wrapbook", "timecard",
  "submit my hours", "kit rental / box rental", "per diem", "mileage", "did my payment go out", "paystub",
  "W-2 / 1099", "onboarding / deal memo / I-9", "sick time".
---

# wrapbook-cli

There's no public Wrapbook worker API. `wrapbook-cli` is a Rust binary that drives the user's own logged-in
Wrapbook session in a dedicated Chrome (CDP `127.0.0.1:9741`): reads are same-origin fetches in the logged-in tab,
writes fill Wrapbook's own forms in a background tab. Wrapbook computes all hours, overtime,
meal penalties and pay; the CLI reads and reports them.

## Before anything
```bash
wrapbook-cli auth status          # "Logged in to Wrapbook."
```
- If it reports `BrowserNotRunning` or `AuthError`, the human has to log in. Tell them to either run
  `wrapbook-cli auth login --terminal` themselves in their own terminal (servers/SSH: they type email, password and
  authenticator code there; Chrome needs a display, e.g. `--display :N`), or run `wrapbook-cli auth login` for the
  Chrome window (you may run `auth login --no-wait` to open it for them). Afterwards check `wrapbook-cli auth status`.
- The login is remembered (remembered device, cookies restored across Chrome restarts); how long is up to Wrapbook.
  `wrapbook-cli browser stop` only closes Chrome and keeps the login; `wrapbook-cli auth logout` ends it. Only log
  out when the user asks.
- **The human must do the login.** Never ask for their password, email-code or authenticator code in chat, never pass
  them as arguments, and never try to type them for them. Send them to `auth login --terminal` instead.
- What the CLI does with credentials: typed into the user's terminal, passed only into Wrapbook's own login form in
  their local Chrome, held in memory briefly, never stored or sent elsewhere.

## As an MCP server
`wrapbook-cli mcp` exposes the same functions as 28 MCP tools (`claude mcp add wrapbook -- wrapbook-cli mcp`, or
`--http ADDR [--path /secret/mcp]` for a hosted connector). Reads: `list_projects`, `project_timecards`, `timecard`,
`payments`, `paystub`, `earnings_summary`, `tax_documents`, `onboarding_status`, ... Writes: `fill_timecard`,
`add_kit_fee`, `add_allowance`, `add_timecard_note`, `request_sick_leave`, `submit_timecard`; they are dry runs unless
`apply=true` (`confirm=true` for submit), only after the user approved the dry run, and the same write gates apply.
If a tool returns a `BrowserNotRunning` / `AuthError` result, call `login`, tell the user to do what it says (log in in the
window it opens, or run `wrapbook-cli auth login --terminal` on the server themselves), then call `login_status`.
Never ask for or pass a password or code.

## Read (safe, use freely)
```bash
W="wrapbook-cli --json"
$W project list                      # id, name, company, rate, kit_rate
$W project show <pid>                # timecards: id, week_ending, gross, status, editable (= draft)
$W timecard show <sid> --project <pid>
$W status submissions                # all current projects
$W status payments                   # payment ids, net pay
$W earnings stub <payment_id>        # earnings lines, taxes, deductions, net
$W earnings summary --year 2026      # per production entity/project; w9_1099_misc flag (≥ $2,000 kit rentals)
$W tax list                          # withholding forms + year-end W-2/1099 ids
$W onboarding status                 # per project: onboarding, I-9, pending signatures, finish_url
$W docs list <pid>
$W invite list                       # project invites waiting for the user
$W onboarding flow <wizard_id>       # steps, current page and items (kind/status/optional) of an onboarding wizard
$W onboarding docs <wizard_id> -o DIR   # save the PDFs of the documents to sign (GET only; may mark them viewed in Wrapbook)
$W sick-leave show
$W notes list <sid> --project <pid>
$W allowance list <sid> --project <pid>
$W invoice list
$W account show                      # masked
$W project contacts <pid>
```
Downloads (to a folder the user chooses):
- `tax download --year Y -o dir`
- `docs download <pid> -o dir`
- `status paystub <id> -o f.pdf`
- `earnings stubs --year Y -o dir`
- `earnings export --year Y -o f.csv`
- `export week <sid> --format csv`

## Write (dry run first, always)
```bash
wrapbook-cli project use <pid> && wrapbook-cli timecard use <sid>     # sid must be a Draft
wrapbook-cli timecard set-day 2026-11-19 --start 8am --end 7pm --meal 1pm-2pm   # stages locally
wrapbook-cli timecard rates                                            # multi-rate deal: list selectable rates
wrapbook-cli timecard set-day 2026-11-20 --start 8am --end 7pm --rate prep   # per-day rate: id or unique part of label
wrapbook-cli import crewcall "Report.csv" --stage                     # or stage days from Crew Call
wrapbook-cli --json timecard save                                     # dry run: exact form data, saves nothing
wrapbook-cli import crewcall-mileage "Report.csv" --check             # dry-run mileage allowances for the in-week days
wrapbook-cli import crewcall-xero "Invoice.csv"                       # preview-only: days/lunch/OT/mileage/kit from Crew Call's Xero export
wrapbook-cli kit add --date D --daily 500 --units 1 --items-file kit.txt --file quote.pdf          # dry run
wrapbook-cli allowance add --kind mileage --date D --miles 42.5 --file log.pdf                     # dry run
wrapbook-cli allowance add --kind expense --date D --amount 22 --notes Parking --file receipt.pdf  # dry run
wrapbook-cli sick-leave request --date D --hours H --project P        # dry run
wrapbook-cli notes add "text" --timecard T --project P               # dry run
wrapbook-cli invite accept <token|name>                              # dry run: preview the invite
wrapbook-cli onboarding confirm-details <wizard_id>                  # dry run: step 1 exactly as pre-filled
```
To actually write, add `--apply` (or `--confirm` for `timecard submit`). `import crewcall-mileage --apply` adds one
mileage allowance per in-week day (dry-runs all first, attaches a generated trimmed log unless `--file`); `import crewcall-xero`
never writes (no day dates or meal times in that export; use `import crewcall` for staging days).
Saves wait for Wrapbook's response: a 4xx comes back as an error with the form's validation text, and a "did not answer"
timeout means check Wrapbook before retrying (never retry blindly). A session in another `WRAPBOOK_CLI_SESSION` file
still honours the default session's `writes_verified`/`submit_verified`.

On day-rate deals Wrapbook records worked days only: `timecard save` marks each day worked and sends no times.
The dry run says so (`worked_day_only`), so don't promise the user that start/end/meal times were recorded.

## Rules
1. **Show the dry run and get the user's explicit OK before any `--apply` or `--confirm`.** Writes stay
   refused until the user has checked one real save and run `config set writes_verified true`. Never set that
   flag (or `submit_verified`, which timecard submit and agent requests also need) or
   `WRAPBOOK_ALLOW_UNVERIFIED=1` yourself.
2. Don't compute pay. Report Wrapbook's numbers from `timecard show` and `earnings stub`.
3. Times accept `07:00`, `7am`, `7:30pm`, `19:30` or `7.5`. A meal is a range (`13:00-13:30`): at most 2 per day,
   and each must fall inside the shift. Overnight wraps produce a warning; ask the user to check them in Wrapbook.
4. Onboarding, profile, bank, tax-withholding and notification settings are **read-only**. Never e-sign
   documents, fill an I-9, W-4, DE 4 or W-9, or tick an attestation. Give the user the `finish_url` from `onboarding status`
   (the wizard URL when `wizard_id` is present). `onboarding docs` only downloads the PDFs so they can be read and summarised.
   The only onboarding write is `onboarding confirm-details --apply`: it submits step 1 as Wrapbook pre-filled it,
   changes no field, and refuses when Wrapbook requires the worker's own certification checkbox. If it refuses, tell
   the user to tick it themselves. Run it only after showing the dry run and getting an explicit OK.
5. Tax PDFs and paystubs contain SSNs and wages. Save them only where the user asks, and never upload or send
   them anywhere unasked.
6. `agent request --apply` notifies the production company, and `invite accept --apply` joins a project. Only use
   them when the user explicitly asks.
7. Submitted timecards can't be edited; the production coordinator must reject them first.
8. Errors come back as `{"error", "message"}` with a non-zero exit. Exit code 2 means a usage or safety-gate problem.
