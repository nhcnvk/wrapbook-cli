# Architecture

## Why a browser
Wrapbook (app.wrapbook.com) has no public worker API. The worker app is server-rendered **Rails + Hotwire** (Turbo frames, Stimulus controllers, flatpickr time pickers). Writes are ordinary Rails form posts with an `authenticity_token`.

Three things rule out a plain HTTP client:
- **Cloudflare bot management** challenges non-browser TLS fingerprints.
- **Auth0** sends you through MFA on every new authorization.
- The app session cookie (`_wrapbook_session`) is a browser-memory **session cookie**, so copies read from Chrome's cookie database are stale.

So the backend is a **dedicated Chrome profile** (`~/.config/wrapbook-chrome`, override with `WRAPBOOK_CHROME_PROFILE`) started with a DevTools port (`WRAPBOOK_CDP_URL`, default `http://127.0.0.1:9741`). The user logs in there once, and `wrapbook_cli/utils/wrapbook_backend.py` connects with Playwright `connect_over_cdp`:
- **Reads** go through `Wrapbook.get_html(path, frame=None)` / `get_bytes(path)`. Each is a same-origin `fetch()` run inside a tab the connection owns. Modal or drawer content is requested with the `Turbo-Frame` header, and PDF downloads follow Wrapbook's redirects to signed storage URLs.
- **Writes** go through `Wrapbook._tab(path)`. It opens the real form, fills it through the page's own JavaScript (`el._flatpickr.setDate(...)`, so Stimulus marks rows dirty and computes totals), then does one of two things:
  - **dry run:** returns `new FormData(form)`
  - **`apply`:** clicks the form's real Save/Submit button

  The tab is always closed with `run_before_unload=False`.

Wrapbook is the source of truth. The CLI never computes pay: it shows Wrapbook's numbers.

## Layout
```
wrapbook_cli/
  cli.py                core Click app: global --json/--dry-run, helpers (emit, with_wrapbook, require_writes…), REPL
  commands/             plugin command groups, registered by commands/__init__.py
    allowances_ext.py   allowance add/list/show/form, import crewcall-mileage
    earnings.py         earnings stub/summary/export/stubs
    account.py          account, sick-leave, notes, project contacts
    invoices.py         invoice, pcard, agent
  core/                 page parsers and domain logic (pure functions + thin fetchers)
    parse.py            projects, dashboards, timecards, forms, payments, tax and documents pages
    timecard.py         time parsing/validation → flatpickr "h:iK" values
    allowances.py       kit/box fee validation;  allowances_ext.py: the other allowance kinds
    projects.py status.py documents.py earnings.py account.py invoices.py importers.py session.py
  utils/
    wrapbook_backend.py Chrome/CDP connection, reads, form-filling writes
    repl.py             interactive prompt
tests/                  offline unit tests + live tests (see docs/TESTING.md)
skills/wrapbook-cli/    agent skill
```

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

## Local state
`core/session.py` stores the pinned project and timecard, staged day edits and settings in `~/.config/wrapbook-cli/session.json` (override with `WRAPBOOK_CLI_HOME` / `WRAPBOOK_CLI_SESSION`). The file is mode 0600 and flock-protected. One-shot commands auto-save it, and `--dry-run` skips the save.

## Rules the code follows
1. Never compute pay locally.
2. Every write is a dry run unless `--apply` (or `--confirm` for submit). All writes are refused until `writes_verified` is set.
3. Never handle the user's password or MFA.
4. Profile, bank, tax-withholding and notification settings are read-only. SSN and bank numbers are masked to the last 4 digits, and DOB is dropped.
5. Onboarding attestations (e-signatures, I-9, W-4) are never automated.
