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

There's no public Wrapbook worker API. `wrapbook-cli` drives the user's own logged-in Wrapbook session in a
dedicated Chrome (CDP `127.0.0.1:9741`) and fills Wrapbook's own forms. Wrapbook computes all hours, overtime,
meal penalties and pay; the CLI reads and reports them.

## Before anything
```bash
wrapbook-cli auth status          # "Logged in to Wrapbook."
```
- If it reports `BrowserNotRunning`, run `wrapbook-cli browser start`. On a headless server, pass `--display :N`
  for the user's xrdp/VNC session.
- If it reports `AuthError`, **the human must log in** in that Chrome window, including MFA. Never try to
  automate the login, and never ask for their password or MFA code.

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
wrapbook-cli import crewcall "Report.csv" --stage                     # or stage days from Crew Call
wrapbook-cli --json timecard save                                     # dry run: exact form data, saves nothing
wrapbook-cli kit add --date D --daily 500 --units 1 --items-file kit.txt --file quote.pdf          # dry run
wrapbook-cli allowance add --kind mileage --date D --miles 42.5 --file log.pdf                     # dry run
wrapbook-cli allowance add --kind expense --date D --amount 22 --notes Parking --file receipt.pdf  # dry run
wrapbook-cli sick-leave request --date D --hours H --project P        # dry run
wrapbook-cli notes add "text" --timecard T --project P               # dry run
```
To actually write, add `--apply` (or `--confirm` for `timecard submit`).

## Rules
1. **Show the dry run and get the user's explicit OK before any `--apply` or `--confirm`.** Writes stay
   refused until the user has checked one real save and run `config set writes_verified true`. Never set that
   flag (or `submit_verified`, which timecard submit and agent requests also need) or
   `WRAPBOOK_ALLOW_UNVERIFIED=1` yourself.
2. Don't compute pay. Report Wrapbook's numbers from `timecard show` and `earnings stub`.
3. Times accept `07:00`, `7am`, `7:30pm`, `19:30` or `7.5`. A meal is a range (`13:00-13:30`): at most 2 per day,
   and each must fall inside the shift. Overnight wraps produce a warning; ask the user to check them in Wrapbook.
4. Onboarding, profile, bank, tax-withholding and notification settings are **read-only**. Never e-sign
   documents or fill an I-9 or W-4. Give the user the `finish_url` from `onboarding status`.
5. Tax PDFs and paystubs contain SSNs and wages. Save them only where the user asks, and never upload or send
   them anywhere unasked.
6. `agent request --apply` notifies the production company. Only use it when the user explicitly asks.
7. Submitted timecards can't be edited; the production coordinator must reject them first.
8. Errors come back as `{"error", "message"}` with a non-zero exit. Exit code 2 means a usage or safety-gate problem.
