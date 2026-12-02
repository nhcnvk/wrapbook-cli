# Testing

## Layout
| File | Tests | What |
|---|---|---|
| `tests/test_core.py` | 80 | Offline unit tests covering time parsing/validation, kit fees, page parsers, the Crew Call importer, session state, CLI staging and safety gates |
| `tests/test_full_e2e.py` | 26 | Live reads, dry-run timecard/kit fills, tax documents, onboarding, and installed-CLI subprocess checks |
| `tests/test_allowances_ext.py` | 80 | Allowance kinds: form parsers, validation, a live dry-run fill of every kind, read views, Crew Call mileage |
| `tests/test_earnings.py` | 39 | Paystub parsing and reconciliation, year summaries checked against the payments list, CSV export, PDF downloads |
| `tests/test_account.py` | 35 | Account (masked), notifications, support files, sick leave, timecard notes, project contacts |
| `tests/test_invoices.py` | 35 | Contractor invoices, the PCard status, agent-request dry runs |

The unit tests use **synthetic** HTML and CSV fixtures shaped like Wrapbook's and Crew Call's markup. They contain no real account data. `tests/fixtures/crewcall_report.csv` is a made-up Crew Call report.

## Running
```bash
pip install -e ".[test]"
pytest tests/test_core.py                      # offline, under a second
wrapbook-cli browser start && wrapbook-cli auth status
WRAPBOOK_CLI_FORCE_INSTALLED=1 pytest          # everything, against your own logged-in account (about 7 minutes)
```
- **No skips.** If the browser isn't running or isn't logged in, the live tests fail.
- **Live targets** are discovered from your account (see `tests/live_targets.py`) and cached in `~/.config/wrapbook-cli/test-targets.json`. Override them with `WRAPBOOK_TEST_PROJECT`/`WRAPBOOK_TEST_TIMECARD`, `WRAPBOOK_TEST_PAID`, `WRAPBOOK_TEST_KIT`, `WRAPBOOK_TEST_ALLOWANCES`, `WRAPBOOK_TEST_CONTRACTOR` and `WRAPBOOK_TEST_EMPLOYEE`.
  - The draft-timecard tests need an **editable draft timecard** on your account.
  - The invoice tests need a contractor ("Invoice based payment") project.
- **Nothing is saved.** Every write test is a dry run against the real form, and it re-reads the draft afterwards: gross, all time fields, allowance count, note count, sick-leave history. It asserts nothing changed. No test passes `--apply` or `--confirm` against Wrapbook, and the `--apply` gates are tested against a stub backend.
- **Subprocess tests** run the installed `wrapbook-cli` command. `WRAPBOOK_CLI_FORCE_INSTALLED=1` makes them fail instead of falling back to `python -m wrapbook_cli`.

## Latest result (v1.1.0)
**295 passed, 0 failed** against a live worker account (Chrome 155, Playwright 1.64, Python 3.11).

Highlights:
- **Timecard gross:** Wrapbook's "Gross wages" equals the sum of the day wages plus the allowances, to the cent.
- **Paystubs:** each one reconciles: net = gross − taxes − deductions, within $0.02.
- **Year summary:** the yearly net matches the payments list within $0.01.
- **PDFs:** tax documents, paystubs and start paperwork all download as valid PDFs (`%PDF-` magic bytes).
- **Masking:** account and paystub JSON contain no SSN-shaped or full bank numbers.

## Known gaps
- **Real saves and submits are untested.** No `--apply` or `--confirm` has run against Wrapbook yet, so these are untested:
  - timecard save, timecard submit and its attestation
  - allowance/kit save, invoice creation, sick-leave requests, notes, agent requests

  All of them stay refused until `config set writes_verified true` (see the README).
- The timecard Submit control only renders on drafts that have entries, so `timecard submit` has only been seen finding nothing.
- Overnight wraps, and some account states never observed live (filled notes, sick-leave history rows, declined invoices, PCards).
