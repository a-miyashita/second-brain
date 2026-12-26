# CLI specification

Related ADRs: 0001, 0009, 0010, 0014, 0015, 0020, 0022, 0024, 0025.

The binary is `second-brain`, with alias `sb`. Examples use `sb`.

## Global options

| Option | Meaning |
|---|---|
| `--home <dir>` | Override `SECOND_BRAIN_HOME` |
| `--json` | Machine-readable output (see "JSON contract") |
| `-v`, `-q` | Verbosity |
| `--no-color` | |

## Commands

Phase: M = MVP, 2 = phase 2, 3 = phase 3. See [mvp-plan.md](mvp-plan.md).

### Setup and configuration

| Command | Phase | Description |
|---|---|---|
| `sb setup` | M | Setup screen (terminal UI) covering the steps below, accounts, settings and secrets ([setup-and-scheduling.md](setup-and-scheduling.md), ADR-0020). Needs a terminal |
| `sb setup --yes` | M | Non-interactive: `home`, `env` (custom home), `schedule` with defaults, `skills` for agents found |
| `sb setup home` | M | Create home directory, DB, permissions, pseudo-accounts |
| `sb setup llm` | M | Create or edit summarizer profiles, test them |
| `sb setup schedule [--time HH:MM] [--deep-day DAY --deep-time HH:MM] [--digest-time HH:MM \| --no-digest] [--systemd] [--remove]` | M | Register or remove scheduled jobs. A time that is not given keeps its registered value |
| `sb setup skills --target copilot\|claude\|codex\|all [--remove]` | M | Install agent skill files |
| `sb setup mcp --client <name> [--apply]` | 2 | Print or apply MCP client config |
| `sb setup env` | M | Persist `SECOND_BRAIN_HOME` when a non-default home is used |
| `sb config` | M | Settings screen (terminal UI). Needs a terminal |
| `sb config list\|get <key>\|set <key> <value>\|unset <key>` | M | Global settings; secrets masked |
| `sb config set-secret <name> [--account <id>]` | M | Store a secret read from a hidden prompt or stdin |
| `sb config edit [--account <id>] [--editor]` | M | Open the settings, or the account's config, in the settings screen. `--editor`: as TOML in `$EDITOR`, validate, write back |

### Accounts and authentication

| Command | Phase | Description |
|---|---|---|
| `sb account add google <id> --client-secret <file> [--label ..] [--features meet,docs,gmail]` | M | Import OAuth client and run consent |
| `sb account add microsoft <id> --client-id <GUID> [--tenant <t>] [--label ..]` | M | Run consent for SharePoint and OneDrive (ADR-0021). No client secret |
| `sb account add slack <id> [--token xoxp-..] [--label ..]` | M | Validate token (`auth.test`) and store |
| `sb account add imap <id> ...` | 3 | |
| `sb account list` / `show <id>` / `disable <id>` / `enable <id>` / `remove <id> [--purge]` | M | `--purge` also deletes the account's entries and raw files |
| `sb auth status` | M | Validity of every account's credentials; exit 1 if any need re-auth |
| `sb auth login <id>` | M | Re-authenticate: Google or Microsoft consent again, or Slack token replacement |
| `sb folder add <account> <url> [--label ..] [--no-recursive] [--max-depth N] [--include GLOB].. [--exclude GLOB].. [--initial-days N] [--max-files N]` | 2 | Add a Drive or SharePoint/OneDrive folder to a Google or Microsoft account for `sb sync` ([folder-sync.md](folder-sync.md), ADR-0022). Prints a preview; fetches nothing |
| `sb folder list [--account ..]` / `remove <account> <label-or-key>` / `check [<account> [<folder>]] [--since AGE]` | 2 | List folders and their coverage; remove one (entries stay); count what the next sync would enter, without writing. `--json` schema `sb.folder/v1` |

### Ingestion

| Command | Phase | Description |
|---|---|---|
| `sb sync [--account ..] [--source ..] [--deep] [--since DATE\|AGE] [--until DATE\|AGE] [--no-summary] [--max-summaries N] [--max-cost USD] [--time-limit DUR] [--dry-run] [--estimate]` | M | Incremental, resumable sync of all enabled accounts and sources (including configured folders, folder-sync.md), then the link stage (link-ingest.md), then pending summaries, then indexing. `--source` also accepts `google.doc` and `microsoft.file` (folder sync only) and `links` (the link stage only). Interrupt any time; re-run to continue (ADR-0012). The first window is `sync.initial_days` (default 30); `--since`/`--until` extend coverage backwards (below, ADR-0016) |

`sb sync --since` / `--until` (ADR-0016):

- `--since X` extends the data **backwards** to X. After the normal forward step, each
  selected scope fetches only `[X, covered_since)` and then records `covered_since = X`.
  Scopes already covered back to X are skipped. Example: after a 30-day first sync,
  `sb sync --since 90d` fetches days 31–90 only.
- `--since X --until Y` fetches the explicit window `[X, Y)` regardless of coverage
  (repair, re-fetch). Coverage is recorded only if the window reaches the covered
  interval (`Y >= covered_since`); otherwise the window is fetched but untracked, and
  the command says so.
- `--until` without `--since` is a usage error. `Y` later than the run start is
  clamped to it.
- `X` and `Y` accept `YYYY-MM-DD`, RFC 3339, or an age such as `90d` or `12w`
  (before the run start). For Slack they are rounded down to local midnight. For synced folders
  they select files by modification time (folder-sync.md "Coverage").
- `--estimate` (pending summaries) and `--dry-run` (queued items) do not fetch, so
  `--since` / `--until` do not change them; they are still validated. Budget caps
  apply as usual.
- `--json` (`sb.sync/v1` and `sb.stats/v1`) adds `coverage`, a list of
  `{"account", "source", "covered_since", "covered_until"}` (additive; `source` is
  `slack` or `google.meet`; `null` means unknown). `covered_since` is the start that
  holds for every scope of the source (the latest one), `covered_until` the earliest
  forward cursor.
- `sb stats` shows the same coverage per account and source.
| `sb ingest <url-or-path>... [--account ..] [--title ..] [--context ..] [--date ..] [--force] [--keep-original] [--no-summary] [--dry-run]` | M ([ingest.md](ingest.md)) | Single-item ingest (Google Docs/Drive, SharePoint/OneDrive, web page, local file). `--context` becomes the `background` section. `--json` schema `sb.ingest/v1` |
| `sb refetch [filters] [--raw-missing]` | M | Fetch raw data again by natural key; enables re-summarization of imported entries |
| `sb reextract [filters]` | M | Re-run `normalize` on stored raw data (no network) |
| `sb summarize [--max-summaries N] [--max-cost USD] [--time-limit DUR] [--retry-failed] [--profile ..]` | M | Process entries with `summary_status = pending/failed` (below the attempt limit) |
| `sb resummarize [filters] [--profile P \| --native] [--where-model M] [--dry-run] [--estimate] [--limit N] [--max-cost USD] [--time-limit DUR] [--force]` | M | Overwrite generated sections for matching entries. Entries already produced by the same profile with the target prompt version and the same body are skipped, so re-running resumes; the recorded model is not compared, so a changed model setting needs `--force` (ADR-0017, see [summarization.md](summarization.md)) |
| `sb import <bundle-dir> [--map kind=account]... [--dry-run]` | M | Import a bundle (see [import-format.md](import-format.md)) |
| `sb scan-links [--since ..] [--account ..] [--kind ..].. [--limit N] [--ingest [--retry]]` | 2 | List the Google Drive and SharePoint/OneDrive links in Slack entries and their state. Read-only by default; `--ingest` records and ingests them for the enabled (or `--kind`) kinds ([link-ingest.md](link-ingest.md), ADR-0022). `--json` schema `sb.scan-links/v1` |

Common filters: `--account`, `--source <source_kind>`, `--since`, `--until`,
`--entry <uid>` (repeatable), `--raw-status`, `--summary-status`.

### Retrieval

| Command | Phase | Description |
|---|---|---|
| `sb search <term>... [--section K] [--source ..] [--account ..] [--since ..] [--until ..] [--limit N]` | M | See [search.md](search.md) |
| `sb show <entry_uid> [--section K]... [--raw [--role R]] [--meta]` | M | Print an entry (Markdown by default). `--raw` prints the raw file path(s) and, with `--role`, the content |
| `sb list [filters] [--limit N]` | M | List entries, newest first |
| `sb recent [--since D] [--until D] [--source K].. [--account A].. [--section K].. [--with-items] [--limit N]` | 2 | Entries by activity time, newest first, with their summary sections and no keyword. Default `--since 1d`. For "what happened today". `--json` schema `sb.recent/v1` ([items.md](items.md#sb-recent), ADR-0024) |
| `sb items [--kind K].. [--status S].. [--mine \| --owner NAME \| --asked-by-me] [--since D] [--until D] [--due-by D] [--account A].. [--source K].. [--scope KEY] [--min-confidence C] [--stale \| --not-stale] [--candidates] [--limit N]` | 2 | Structured items (decisions, actions, resolved matters, open questions, accomplishments) by kind, effective status, person and period. `--mine` uses the accounts' aliases. `--candidates` adds possible resolutions of open items. `--json` schema `sb.items/v1`, with a `coverage` object ([items.md](items.md#sb-items), ADR-0024) |
| `sb digest today [--publish] [--to SINK].. [--sync] [--force]` | 2 | Today's open TODOs of the user, grouped by due date. Prints them; `--publish` sends them to `digest.sinks`, once per day. `--json` schema `sb.digest/v1` ([digest.md](digest.md), ADR-0025) |
| `sb digest setup slack-dm --account <id> --from <id>[,<id>..]\|all` | 2 | Turn on the Slack DM. The bot token is read from a hidden prompt or stdin. Sends nothing. Schema `sb.digest-setup/v1` |
| `sb digest status` | 2 | The last publications. Schema `sb.digest-status/v1` |
| `sb stats` | M | Counts by account, source, raw status and summary status/model, and summarization spend against the weekly and monthly budget (ADR-0013) |
| `sb budget [--weeks N] [--months N] [--by-model]` | M | Summarization spend (computed by this tool) against the weekly and monthly budget: current periods, history, total and breakdown by model. See [summarization.md](summarization.md#history) (ADR-0013) |
| `sb review [filters] [--channel ..] [--limit N] [--detail-lines N] [--full] [--all]` | M | Show generated sections next to the source text (Slack: the rendered conversation; Meet: the transcript excerpt) to check summary quality by eye. Newest first; `--all` includes entries without summaries. Also useful before and after `sb resummarize` |

### Operations

| Command | Phase | Description |
|---|---|---|
| `sb doctor [--online] [--fix]` | M | See [doctor.md](doctor.md) |
| `sb index rebuild` | M | Rebuild the active search backend(s) |
| `sb mcp` | 2 | Run the MCP server over stdio |
| `sb reconcile [--since D] [--entry UID].. [--rebuild] [--estimate] [--dry-run] [--max-cost USD] [--time-limit DUR]` | 3 | Link items of different entries (`resolves`, `supersedes`) with one small LLM call per entry. Also the last stage of `sb sync`. Built after `sb items --candidates` has been used ([items.md](items.md#reconcile-stage-later-phase), ADR-0024) |
| `sb version` | M | Version, build target, skill version |

### Implementation notes

Options added during implementation (all additive):

- Hidden global `--trigger schedule`: marks a run as scheduled where the job
  definition cannot set `SB_TRIGGER` (Windows Task Scheduler).
- `sb search --all-sections`: every matching section instead of the best one per
  entry (search.md).
- `sb setup llm [--preset anthropic|openai|claude_cli|copilot_cli|codex_cli|antigravity_cli|local] [--name N]
  [--model M] [--base-url URL] [--no-default] [--no-test]` for non-interactive use.
- `sb setup schedule --dry-run` prints the task XML, plists, crontab block or
  systemd units without installing them.
- `sb account add google --no-browser`, `sb account add microsoft --no-browser`, `sb auth login <id> --no-browser`,
  `sb auth status --online`, `sb account remove <id> --purge --yes`.
- `sb summarize --estimate`.
- `D` of `sb recent` and `sb items` accepts `today` (local midnight in the OS time zone) in addition to the forms of `sb sync --since`.
- `sb items --mine` exits with 64 and error code `aliases.empty` when no alias is known (accounts-and-auth.md#self-aliases).
- Error codes in `sb.error/v1` include `usage`, `home.not_initialized`,
  `sync.locked`, `entry.not_found`, `account.not_found` and `failed`.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Success |
| 1 | Completed with problems. For `sync`: partial. For `doctor`: warnings. For `auth status`: re-auth needed |
| 2 | Failure (`doctor`: errors) |
| 64 | Usage error |
| 75 | Another sync holds the lock (temporary failure) |
| 130 | Interrupted by a signal (Ctrl+C / SIGTERM). Committed work is kept; re-run to continue |

A run that stops because of `--max-*` / `--time-limit` exits with 0 and reports
what remains.

## Interruption (ADR-0012)

- The first Ctrl+C / SIGINT / SIGTERM (Windows: Ctrl+C, Ctrl+Break, console close)
  starts a graceful stop:
  - no new work is started;
  - in-flight work is committed within `pipeline.shutdown_grace_secs`;
  - the run is recorded as `interrupted`.
- A second signal aborts immediately.
- Every long-running command (`sync`, `summarize`, `resummarize`, `refetch`,
  `import`, `index rebuild`) follows these rules.

## JSON contract

- Every `--json` output is a single object:
  - `{"schema": "sb.<command>/v1", ...}` on success;
  - `{"schema": "sb.error/v1", "error": {"code", "message"}}` on failure.
- Fields may be added without a version bump. Removing or renaming a field, or
  changing its meaning, bumps `vN`.
- Timestamps are RFC 3339.
- Section kinds use the English keys. Human-readable output localizes labels
  according to `display.language` (`ja` / `en`; defaults to the OS locale).

`sb search --json` example:

```json
{
  "schema": "sb.search/v1",
  "query": {"terms": ["CSV"], "section": "decisions", "limit": 8},
  "hits": [{
    "entry_uid": "01J9...",
    "title": "Daily Dev Standup",
    "source_kind": "google.meet",
    "account": {"id": "work-google", "label": "Work"},
    "date": "2026-09-03T00:15:00Z",
    "section": "decisions",
    "snippet": "... will proceed with CSV ...",
    "score": 12.3,
    "cite_url": "https://docs.google.com/document/d/.../edit"
  }]
}
```

`cite_url` is `source_url`, falling back to `metadata.transcript_url`, then the
local raw path.
