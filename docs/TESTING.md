# Testing

## Layout
| File | Tests | What |
|---|---|---|
| `tests/core.rs` | 43 | Offline: time parsing/validation, kit fees, page parsers, the Crew Call importer, session state, staging and safety gates |
| `tests/allowances.rs` | 24 | Offline: allowance kinds, form parsers, validation, read views |
| `tests/earnings.rs` | 18 | Offline: paystub parsing and reconciliation, year summaries, CSV export |
| `tests/account.rs` | 18 | Offline: account (masked), notifications, support files, sick leave, notes, project contacts |
| `tests/invoices.rs` | 16 | Offline: contractor invoices, the PCard status, agent requests |
| `tests/parity.rs` | 4 | Offline: regressions found by the parity tools |
| `tests/live.rs` | 30 | Live, all `#[ignore]`: the built binary against your logged-in Wrapbook account (dry runs only) |

The offline tests use **synthetic** HTML and CSV fixtures shaped like Wrapbook's and Crew Call's markup. They contain no real account data. `tests/fixtures/crewcall_report.csv` is a made-up Crew Call report.

## Running
```bash
cargo test                                                   # offline, a few seconds, no browser
wrapbook-cli browser start && wrapbook-cli auth status       # the live suite needs the logged-in Chrome
cargo test --test live -- --ignored --test-threads=1         # live, against your own account (slow: every command loads pages)
cargo clippy --all-targets
```
Run the live tests with `--test-threads=1`: they share one Chrome, and the CLI opens and closes tabs in it.

## The live suite
`tests/live.rs` runs `env!("CARGO_BIN_EXE_wrapbook-cli")` with `--json` and checks the output. It ports the old Python end-to-end tests (reads, dry-run writes, tax documents, onboarding, account, sick leave, notes, allowances, earnings, contractor invoices).
- **No skips.** If the browser isn't running or isn't logged in, or the account lacks the data a test needs, the test fails with a message saying what to set.
- **Targets are discovered** at runtime from your account and cached only for that run. Override them with `WRAPBOOK_TEST_PROJECT` + `WRAPBOOK_TEST_TIMECARD` (an editable draft), `WRAPBOOK_TEST_PAID` (`pid/sid,pid/sid`), `WRAPBOOK_TEST_KIT` (`pid/kit_id`), `WRAPBOOK_TEST_ALLOWANCES` (`pid/sid`), `WRAPBOOK_TEST_CONTRACTOR` and `WRAPBOOK_TEST_EMPLOYEE`.
  - The draft-timecard tests need an **editable draft timecard** on your account.
  - The invoice tests need a contractor ("Invoice based payment") project.
- **Nothing is saved.** No test passes `--apply` or `--confirm`. `run()` asserts that, and gives every command a fresh temp dir as `WRAPBOOK_CLI_HOME`/`WRAPBOOK_CLI_SESSION` (never `~/.config/wrapbook-cli`), which has no `writes_verified`, so the CLI's own gates would refuse a write anyway.
- **Dry runs are re-checked.** Each write test snapshots the draft (dashboard row, computed timecard, allowances, notes) before and after, and asserts it's identical.
- **Hourly and day-rate deals** both pass. On a day-rate deal `timecard save` reports the staged days in `worked_day_only` and sends no times, and the assertions check whichever applies.
- **No personal data in the tests.** IDs are discovered at runtime, and test output never prints payload values.

## Parity tools (need the Python version)
`tools/parity.py` and `tools/cli_parity.py` compare the Rust port with the Python implementation it replaced. That implementation is no longer in this tree; it's at git tag `v1-python`:
```bash
git worktree add ../wrapbook-cli-py v1-python
python3 -m venv ../wrapbook-cli-py/.venv && ../wrapbook-cli-py/.venv/bin/pip install -e ../wrapbook-cli-py
cargo build
PY=../wrapbook-cli-py/.venv/bin/python
$PY tools/cli_parity.py                                  # command/option surface: Click tree vs clap tree
$PY tools/parity.py --py-tests ../wrapbook-cli-py/tests  # parsers on the Python tests' synthetic fixtures
$PY tools/parity.py --redact path/to/captured/pages/     # your own saved pages, values hidden in the diff
```
- Both take the checkout with `--py-repo PATH` or `$WRAPBOOK_PY_REPO` (default `../wrapbook-cli-py`), and `--bin` for the Rust binary (default `target/debug/wrapbook-cli`). Run `--help` on either.
- `parity.py` drives the hidden `wrapbook-cli debug parse <parser> <file>`. Run it with `PYTHONHASHSEED=0` for stable key order, and use `--redact` on private captures.
- Fixtures in `tests/parity.rs` are the regressions these tools found.

## Known gaps
- **Real saves and submits are untested.** No `--apply` or `--confirm` has run against Wrapbook from the test suites, so these are untested end to end:
  - timecard save and submit (and its attestation)
  - allowance/kit save, invoice creation, sick-leave requests, notes, agent requests, invite accept, onboarding confirm-details

  All of them stay refused until `config set writes_verified true` (see the README).
- The timecard Submit control only renders on drafts that have entries, so `timecard submit` has only been seen finding nothing.
- Overnight wraps, and some account states never observed live (filled notes, sick-leave history rows, declined invoices, PCards).
