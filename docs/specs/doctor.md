# `sb doctor`

Related ADRs: 0003, 0009, 0011, 0017, 0022, 0024.

`sb doctor [--online] [--fix] [--json]` runs health checks and lists open issues.

- Exit codes: `0` all OK, `1` warnings, `2` errors.
- Without `--online` it makes **no network calls**.

## Checks

| ID | Check | Severity when failing | `--fix` |
|---|---|---|---|
| `home.exists` | `SECOND_BRAIN_HOME` exists and is writable | error | create |
| `home.permissions` | Home `0700`, DB files `0600` (Windows: owner-only ACL) | error | tighten |
| `db.integrity` | `PRAGMA quick_check` | error | — |
| `db.migrations` | Schema is current (binary newer → migrate; DB newer → error) | error | migrate |
| `db.backup` | A backup newer than 30 days is known (setting `backup.last_at`), informational until `sb backup` exists | info | — |
| `raw.consistency` | Entries with `raw_status = present` have their files; segments are contiguous; hashes spot-checked (sample of 50) | warning | mark `missing` |
| `raw.orphans` | Files under `raw/` or `tmp/` not referenced by any `raw_objects` row (left by an interrupted run) | info | delete |
| `sync.queue` | Items in `sync_queue` older than 7 days, or at their attempt limit | warning | — |
| `config.legacy_keys` | An account config still has `backfill_days`, `drive_backfill_days` or `calendar_days`, which are ignored since ADR-0016 | info | — (`sb config edit --account <id>`, remove the keys) |
| `accounts.status` | No account in `needs_reauth` | error | — (use `sb auth login`) |
| `accounts.online` (`--online`) | Google and Microsoft token refresh works; Slack `auth.test` succeeds; required scopes present | error | — |
| `llm.profiles` | Every profile referenced by `summary.profile.*` exists; the secret or env var is present; the CLI binary is found on `PATH` | error | — |
| `llm.antigravity_permissions` | A profile uses `antigravity_cli` and `~/.gemini/antigravity-cli/settings.json` is unparsable or has a non-empty `permissions.allow` (the provider refuses to run, ADR-0017) | error | — (remove the allow rules, or use another provider) |
| `llm.budget` | Reports the spend of this week and month against `summary.budget.*`; warns when either cap is reached; is an error while the issue `llm.unpriced` is open (a paid profile has no known price while a cap is enabled) | warning (cap reached) / error (`llm.unpriced`) | — (raise the cap with `sb config set`, or set `llm.prices`) |
| `llm.online` (`--online`) | A 1-token test call per used profile. For `local_llm`: server reachability, `start_command` availability, and warm-up latency (includes model load if not loaded) | warning | — |
| `schedule.registered` | Scheduled jobs exist and point to this binary and home | warning | re-register |
| `digest.config` | A digest destination is turned on: it has its account, bot token, DM and `source_accounts`, and the account is still the same user. Warning when the job is registered without a destination | error | — (`sb digest setup slack-dm`) |
| `digest.recent` | The digest job is registered for two days or more: a digest of the last two days was sent | warning | — (`sb digest status`) |
| `digest.online` (`--online`) | `auth.test` with the bot token succeeds; workspace and scopes match. Sends nothing | error | — |
| `runs.recent` | The last scheduled `sync` finished within 36 h and was not `failed`. An `interrupted` or `stopped_by_limit` run is reported with the remaining work | warning / error (failed) | — |
| `summaries.backlog` | Count of `pending`/`failed` summaries, and entries at the attempt limit | warning if failed > 0 | — |
| `folders.access` (`--online`) | Every configured folder resolves and can be listed (the root only). Opens `folder.unavailable` otherwise | error | — |
| `folders.too_large` | A folder with an open `folder.too_large` issue (files in scope above `max_files`) | warning | — (raise `max_files`, narrow `include`/`exclude`, or reduce `initial_days`) |
| `links.pending` | Links of an enabled kind that are `pending` because the kind has no eligible account (per kind), and the number of `abandoned` links (link-ingest.md) | info | — |
| `docs.meet_overlap` | A Drive file ID that is both a `google.doc` and a `google.meet` entry (a folder sync of a Meet notes folder) | info | — |
| `meet.transcripts` | Share of meet entries without a transcript (informational) | info | — |
| `items.coverage` | Entries with a summary but no items, split into: summarized with a prompt older than the item prompts, `source_native`, and below the summary thresholds. Informational: the count tells how much of the past `sb items` cannot see | info | — (`sb resummarize --estimate`, summarization.md) |
| `meet.profile` | Meet entries exist and `google.meet` resolves to an LLM profile: says that notes and transcripts are sent to that provider (ADR-0024) | info | — (`sb config set summary.profile.google.meet native` keeps Gemini's notes) |
| `accounts.aliases` | Every enabled account has at least one alias, and the union of all aliases is not empty. Without aliases `sb items --mine` fails (accounts-and-auth.md#self-aliases) | info per account; warning when the union is empty and the catalog has items | — (`sb auth login <id>`, or `extra_aliases` in `sb config edit --account <id>`) |
| `skills.version` | Installed skills match the binary's embedded version | warning | reinstall |
| `index.consistency` | FTS row count matches the sections count | warning | `index rebuild` |
| `disk.usage` | Size of home; warn when free disk space < 1 GB | warning | — |

After the checks, all **open issues** from the `issues` table are listed, grouped by
severity, with `first_seen_at` / `last_seen_at` and a suggested command (e.g.
`sb auth login acme-slack`).

## Output

Human output uses one line per check (`✔` / `!` / `✖`) and then the issues.

`--json`:

```json
{"schema": "sb.doctor/v1",
 "status": "warning",
 "checks": [{"id": "home.permissions", "status": "ok"},
            {"id": "runs.recent", "status": "warning",
             "message": "last scheduled sync 2 days ago",
             "hint": "check the scheduled task"}],
 "issues": [{"code": "auth.needs_reauth", "severity": "error",
             "account": "acme-slack", "message": "...",
             "hint": "sb auth login acme-slack"}]}
```
