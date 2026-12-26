# Data model (catalog schema)

Related ADRs: 0002, 0003, 0005, 0007, 0011, 0013, 0014, 0017, 0022, 0023, 0024, 0025.

SQLite, WAL mode, `foreign_keys = ON`. Timestamps are stored as RFC 3339 text in UTC.
IDs named `id INTEGER` are internal rowids. Entry IDs exposed to users are
`entry_uid`, a ULID string.

## Tables

### `schema_migrations`
`version INTEGER PRIMARY KEY, applied_at TEXT`

### `settings`
Key-value settings, with dotted keys and JSON values.

| Column | Type | Notes |
|---|---|---|
| `key` | TEXT PK | e.g. `summary.profile.default`, `summary.budget.weekly_usd`, `search.backends`, `notify.sinks` |
| `value` | TEXT (JSON) | |
| `updated_at` | TEXT | |

Per-account settings live in `accounts.config`, not here.

### `accounts`

| Column | Type | Notes |
|---|---|---|
| `id` | TEXT PK | user-chosen slug, immutable |
| `kind` | TEXT | `google`, `microsoft`, `slack`, `imap`, `local`, `web` |
| `label` | TEXT | display name |
| `identity` | TEXT | e.g. `alice@example.com`, `T0123:U0456` (Slack), `<tid>:<oid>` (Microsoft) |
| `config` | TEXT (JSON) | source settings, e.g. Slack `full_channels`. Also `aliases` (names and emails of the user, collected automatically, read-only) and `extra_aliases` (optional, user-edited); see [accounts-and-auth.md](accounts-and-auth.md#self-aliases). A Slack account with the digest also has `digest_dm_channel` and `digest_dm_identity` (written by `sb digest setup`, read-only) |
| `status` | TEXT | `active`, `disabled`, `needs_reauth` |
| `created_at`, `updated_at` | TEXT | |

The `local` and `web` pseudo-accounts are created by `sb setup home`.

### `secrets`

| Column | Type | Notes |
|---|---|---|
| `scope` | TEXT | `account:<id>` or `global` |
| `name` | TEXT | e.g. `google.refresh_token`, `google.oauth_client`, `microsoft.refresh_token`, `slack.user_token`, `slack.bot_token` (digest only, ADR-0025), `anthropic.api_key` |
| `value` | TEXT | never logged or printed unmasked |
| `expires_at` | TEXT NULL | |
| `updated_at` | TEXT | |

Primary key: `(scope, name)`.

### `entries`

| Column | Type | Notes |
|---|---|---|
| `id` | INTEGER PK | |
| `entry_uid` | TEXT UNIQUE | ULID, public ID |
| `account_id` | TEXT FK | |
| `source_kind` | TEXT | |
| `source_id` | TEXT | source-native ID |
| `source_url` | TEXT NULL | canonical link to the original |
| `title` | TEXT | |
| `source_created_at` | TEXT NULL | when the original was created (meeting start, first message, doc created) |
| `source_updated_at` | TEXT NULL | last modification of the original (last reply, doc modified) |
| `ingested_at` | TEXT | first registration in second-brain (preserved on import) |
| `updated_at` | TEXT | last change of this row or its sections |
| `raw_status` | TEXT | `present`, `missing`, `fetch_failed` |
| `raw_hash` | TEXT NULL | hash over the raw bundle |
| `summary_status` | TEXT | `none` (source has no summary step), `pending`, `done`, `skipped` (below thresholds), `failed` |
| `summary_attempts` | INTEGER | failed attempts since the last success; entries at `summary.max_attempts` are not retried automatically |
| `summary_error` | TEXT NULL | last error message |
| `fetch_state` | TEXT (JSON) NULL | source-defined incremental state, e.g. `{"last_ts": "..."}` for Slack |
| `metadata` | TEXT (JSON) | source-specific; see per-source specs |
| `origin` | TEXT | `sync` (including folder sync), `ingest`, `link` (ingested from a Slack link, ADR-0022), `import`. An existing entry keeps its origin when another path reaches it |

Unique key: `(account_id, source_kind, source_id)`.
Indexes: `(source_kind, source_created_at)`, `(account_id)`, `(summary_status)`,
`(raw_status)`.

### `raw_objects`

| Column | Type | Notes |
|---|---|---|
| `id` | INTEGER PK | |
| `entry_id` | FK → entries ON DELETE CASCADE | |
| `role` | TEXT | `primary`, `notes`, `transcript`, `attachment`, `extracted_text`. For `google.doc`, `microsoft.file`, `web.page` and `local.file` the raw data is the `extracted_text` object; `primary` (the original bytes) exists only with `--keep-original` (ADR-0014) |
| `seq` | INTEGER | segment number, 0-based. Appending sources add segments; a replace writes only 0 |
| `path` | TEXT | relative to `$SECOND_BRAIN_HOME` |
| `media_type` | TEXT | |
| `sha256` | TEXT | |
| `size` | INTEGER | |
| `fetched_at` | TEXT | |

Unique: `(entry_id, role, seq)`. The file path is deterministic
(`<role>.<seq>.<ext>`), so re-writing an uncommitted segment after a crash
overwrites the orphan. A full refetch deletes all segments and writes segment 0.
`raw_hash` in `entries` is the hash over all segments in order.

### `sections`

| Column | Type | Notes |
|---|---|---|
| `id` | INTEGER PK | FTS content rowid |
| `entry_id` | FK ON DELETE CASCADE | |
| `kind` | TEXT | `overview`, `decisions`, `action_items`, `details`, `background` |
| `origin` | TEXT | `generated`, `extracted`, `user` |
| `position` | INTEGER | ordering |
| `text` | TEXT | Markdown |

At most one section per `(entry_id, kind)`. Re-summarization replaces only rows
with `origin = 'generated'`.

### `summaries`

At most one row per entry, overwritten on regeneration (ADR-0005).

| Column | Type | Notes |
|---|---|---|
| `entry_id` | PK, FK | |
| `generator_kind` | TEXT | `llm_api`, `llm_cli`, `local_llm`, `source_native` |
| `provider` | TEXT | `anthropic`, `openai`, `google`, `claude-cli`, `copilot-cli`, `codex-cli`, `antigravity-cli`, `openai-compatible`, ... |
| `model` | TEXT | The model that produced the summary: for `llm_cli` the model the CLI reported (e.g. `claude-haiku-4-5-20251001`, ADR-0017), else the configured model; `gemini-meet-notes` for native. Older rows may hold an alias such as `haiku` |
| `profile` | TEXT NULL | summarizer profile name used |
| `prompt_version` | TEXT NULL | e.g. `entry-summary/v1`; NULL for `source_native` |
| `input_hash` | TEXT | `b2:<sha256 of the body>` for `llm_*` (ADR-0017); empty = unknown baseline (adopted without regenerating); the native hash for `source_native`. Pre-`b2` values are rewritten by the hash upgrade |
| `generated_at` | TEXT | for imported entries, the original time if known |
| `usage` | TEXT (JSON) NULL | tokens in/out, duration, and the reported `model` when there is one. For prompts that extract items, also `items`: `{"kept", "downgraded", "dropped"}` (items.md) |

### `items`

Structured conclusions of an entry (ADR-0024, migration `0005`; semantics in
[items.md](items.md)). **Generated data**, owned by the entry: replaced together with the
summary in `commit_summary`, with no history.

| Column | Type | Notes |
|---|---|---|
| `id` | INTEGER PK | Internal. Not stable across re-summarization |
| `entry_id` | INTEGER FK → entries ON DELETE CASCADE | |
| `ordinal` | INTEGER | Position in the summary output, 0-based. Public reference: `<entry_uid>#<ordinal>` |
| `kind` | TEXT | `decision`, `action`, `resolved`, `question`, `accomplishment` |
| `text` | TEXT | One sentence in the summary language |
| `status` | TEXT NULL | `action`: `open`, `done`, `dropped`. `question`: `open`, `answered`. NULL for the other kinds. The item's **own** status; the effective status is computed at query time |
| `owner`, `requester` | TEXT NULL | Raw references as the input wrote them (names). "Mine" is decided at query time |
| `due` | TEXT NULL | `YYYY-MM-DD` |
| `actors` | TEXT (JSON) | Array of raw references. `[]` if unknown |
| `occurred_at` | TEXT NULL | UTC RFC 3339; the fallback chain is in items.md |
| `confidence` | TEXT | `high`, `medium`, `low` |
| `evidence` | TEXT NULL | Verbatim quote, at most 200 characters |
| `scope_key` | TEXT | `slack:<channel_id>`, `meet:<recurring_event_id>`, `meet:title:<title>`, `<source_kind>:<source_id>` |

Unique: `(entry_id, ordinal)`. Indexes: `items(kind, status)`, `items(scope_key, occurred_at)`,
`items(occurred_at)`. There is no provenance column: the generator, model, profile and
prompt version are those of the entry's `summaries` row, written in the same transaction.

### `item_links`

Links between items of **different** entries (ADR-0024). **Derived and rebuildable**, like
the search index: it can be emptied and recomputed from `items`. Created by migration
`0005`, empty and unwritten until the reconcile stage exists (items.md).

| Column | Type | Notes |
|---|---|---|
| `id` | INTEGER PK | |
| `from_item` | INTEGER FK → items ON DELETE CASCADE | The later item: the one that closes, replaces or repeats |
| `to_item` | INTEGER FK → items ON DELETE CASCADE | The earlier item |
| `relation` | TEXT | `resolves`, `supersedes`, `same_as` (reserved; not written) |
| `confidence` | TEXT | `high`, `medium`, `low` |
| `evidence` | TEXT NULL | Quote taken from the `from` item |
| `linked_by_model` | TEXT | Resolved model of the call that judged the pair |
| `prompt_version` | TEXT | e.g. `item-reconcile/v1` |
| `created_at` | TEXT | |

Unique: `(from_item, to_item, relation)`. Indexes on `from_item` and `to_item`. A
re-summarization deletes the entry's items, so both directions of its links disappear by
cascade; the reconcile queue (a later migration, items.md) re-judges the entries on the
other end.

### `llm_usage`

Append-only ledger of paid summarization attempts (ADR-0013). Migration `0002`.

| Column | Type | Notes |
|---|---|---|
| `id` | INTEGER PK | |
| `at` | TEXT | RFC 3339 UTC time the attempt finished |
| `run_id` | INTEGER NULL | the `sync` run that made the call, if any (no foreign key: runs may be pruned) |
| `entry_id` | INTEGER NULL | the entry the attempt was for; no foreign key, so the ledger outlives deleted entries |
| `profile` | TEXT | summarizer profile name |
| `generator_kind` | TEXT | `llm_api`, `llm_cli`, `local_llm` |
| `provider` | TEXT | |
| `model` | TEXT | Same as `summaries.model`: the resolved model for `llm_cli` (ADR-0017) |
| `input_tokens`, `output_tokens` | INTEGER | |
| `calls` | INTEGER | LLM calls the attempt made (more than one for a repair, a retry or map-reduce) |
| `cost_usd` | REAL NULL | provider-reported or tokens times price; `0` for `local_llm`; NULL when no price is known |
| `outcome` | TEXT | `ok`, `failed` (billed but no usable summary) |

Index: `llm_usage(at)`. Rows are never updated or deleted by the tool. The same
migration creates `budget_periods` and inserts the budget settings with `INSERT OR IGNORE`:
`summary.budget.weekly_usd = 2.0` and `summary.budget.monthly_usd = 10.0`.

### `budget_periods`

One row per budget period that the tool has evaluated (ADR-0013). It holds the
**budget side** of the history. The spend is never stored here: it is the sum of
`llm_usage.cost_usd` for `at` in `[starts_at, ends_at)`.

| Column | Type | Notes |
|---|---|---|
| `kind` | TEXT | `week` or `month` |
| `period_start` | TEXT | Local calendar date of the first day: the Monday of a week, or the 1st of a month (e.g. `2026-10-05`). Primary key together with `kind` |
| `starts_at`, `ends_at` | TEXT | The period boundaries as UTC instants, fixed when the row is created. A later change of the OS time zone does not move past periods |
| `cap_usd` | REAL NULL | The cap at the last evaluation in this period. NULL = the cap was disabled |
| `cap_updated_at` | TEXT | When `cap_usd` was last written |
| `stopped_at` | TEXT NULL | When the cap first stopped a run in this period; NULL if it never did |

The summarize stage upserts the rows of the current week and month each time it
evaluates the budget (and when it stops because of a cap). Reading never writes.
Periods in which the tool did not run summarization have no row.

### `sync_state`
Per-account, per-source cursors (Slack conversation `last_ts`, thread watch lists,
Calendar sync window, and so on).

Scopes that fetch by time range (a Slack conversation, the Meet `calendar` and
`drive` strategies) store their fetched interval in the value as
`covered_since` (start) and the forward cursor (`covered_until`: Slack `oldest`,
Meet `last_time_max` / `modified_after`). The interval is contiguous, and a missing
`covered_since` means "unknown" (ADR-0016). No migration is needed: the value is JSON.

`account_id, source_kind, key TEXT, value TEXT (JSON), updated_at` — primary key
`(account_id, source_kind, key)`.

### `sync_queue`
Discovered-but-unprocessed work, persisted in the same transaction as the cursor that
discovered it (ADR-0012).

| Column | Notes |
|---|---|
| `account_id`, `source_kind`, `source_id` | natural key of the item to fetch (PK) |
| `reason` | e.g. `new_thread`, `new_replies`, `watched`, `mention`, `calendar_attachment` |
| `hint` | JSON, e.g. `{"latest_reply": "..."}` to decide whether a fetch is needed |
| `enqueued_at`, `attempts`, `last_error` | |

A row is deleted in the transaction that commits the fetched entry.

### `discovered_links`
Document links found in Slack entries and their ingest state (ADR-0022, migration `0004`).
Mutable state, one row per `(account_id, link_key)`. Columns, statuses and the stage that
uses it: [link-ingest.md](link-ingest.md#table-discovered_links-migration-0004).

### `cache`
Expiring cache, for example the Slack user directory.

`account_id, key, value (JSON), expires_at` — primary key `(account_id, key)`.

### `runs`

| Column | Notes |
|---|---|
| `id` | |
| `command` | `sync`, `sync --deep`, `ingest`, `resummarize`, `refetch`, `import`, `digest`, ... |
| `trigger` | `manual`, `schedule`, `mcp` |
| `started_at`, `finished_at` | |
| `status` | `running`, `ok`, `partial`, `failed`, `interrupted`, `stopped_by_limit` |
| `stats` | JSON: per account/source counts of new, updated, summarized, failed; estimated LLM cost |
| `error` | |

### `issues`

| Column | Notes |
|---|---|
| `id` | |
| `code` | stable string, e.g. `auth.needs_reauth`, `sync.rate_limited`, `llm.failed`, `raw.fetch_failed` |
| `severity` | `info`, `warning`, `error` |
| `account_id` | nullable |
| `entry_id` | nullable |
| `message` | |
| `first_seen_at`, `last_seen_at`, `resolved_at` | |
| `notified_at` | |

Uniqueness: an open issue is unique by `(code, account_id, entry_id)`. Repeated
occurrences update `last_seen_at`.

### `publications`

Digests sent to a destination (ADR-0025, migration `0006`, [digest.md](digest.md#publications)):
`id, kind, local_date, sink, status, attempts, external_ref, item_count, error, started_at,
finished_at`, unique by `(kind, local_date, sink)`. Holds no message text.

### Search backend tables (`sqlite-fts`)

```sql
CREATE VIRTUAL TABLE fts_sections USING fts5(
  title, text, tokenize='trigram'
);  -- rowid = sections.id; title denormalized from entries
```

The table is a regular FTS5 table, which stores its own copy of the text. This is
the simplest option that keeps `snippet()` working: a contentless table cannot
produce snippets, and an external-content table would need the exact old values
for every delete. The text copy is small next to the trigram index. The table is
maintained by the backend, not by triggers: before an entry's sections change,
its rows are deleted by `rowid`, and afterwards they are inserted again. That
keeps backends swappable.

## Metadata JSON (common keys)

| Key | Used by |
|---|---|
| `participants`: `[{name, email?}]`, `absentees`, `self_names` (names of the Calendar attendee flagged `self`, for the account's aliases) | google.meet |
| `transcript_url`, `calendar_url`, `recurring`, `recurring_event_id` | google.meet. `recurring_event_id` is the Calendar `recurringEventId`, the stable series key for `scope_key` (ADR-0024); absent for one-off meetings and for entries fetched before it was stored (`sb refetch` fills it) |
| `channel_id`, `channel_name`, `channel_kind` (`channel`, `private`, `dm`, `group_dm`), `thread_ts`, `message_count` | slack.* |
| `drive_file_id`, `mime_type`, `owners`, `drive_modified_time`, `export_format` | google.doc |
| `drive_id`, `item_id`, `drive_type`, `mime_type`, `file_name`, `owners`, `ms_modified_time`, `ms_etag` | microsoft.file |
| `fetched_url`, `final_url`, `canonical_url`, `site_name`, `content_type`, `http_last_modified`, `http_etag` | web.page |
| `path`, `file_name`, `size`, `media_type`, `file_mtime` | local.file |
| `context`, `title_override`, `date_override` | google.doc, microsoft.file, web.page, local.file: values given to `sb ingest`, stored with the fetch metadata |
| `sync_folder`, `folder_path` | google.doc, microsoft.file made by folder sync: the folder key and the path of the file's folder from the configured root (folder-sync.md). `folder_path` becomes the summary's `location` (ADR-0023) |
| `link_context`, `discovered_via` | google.doc, microsoft.file made from a Slack link: the Slack excerpt (the summary's `referenced_in`) and `{entry_uid, title, url}` of the first referencing Slack entry (link-ingest.md) |
| `extractor`, `doc_title`, `doc_created`, `doc_modified`, `text_truncated`, `page_count`, `sheet_names`, `slide_count`, `extract_warnings`, `original_sha256`, `original_size` | google.doc, microsoft.file, web.page, local.file: written at fetch time with the extraction (extract.md) |
| `import_ref` | imported entries: the entry's identifier in the exporting tool |

## Invariants

1. `(account_id, source_kind, source_id)` identifies an entry forever. `entry_uid`
   never changes once assigned.
2. `raw_status = present` ⇔ at least one `raw_objects` row exists and all
   referenced files exist. Doctor checks this. Segment numbers of a role are
   contiguous from 0.
5. A `sync_state` cursor never points past an item that is neither committed as an
   entry nor present in `sync_queue`.
3. `summary_status = done` ⇒ a `summaries` row exists. The row is kept while an
   entry whose input changed waits for re-summarization (`pending`), so its old
   generated sections stay searchable and attributed until they are replaced.
4. A `source_native` summary never gets a `prompt_version`.
5. A summary written by a paid summarizer has at least one `llm_usage` row written
   in the same transaction. The spend of a period is `SUM(cost_usd)` over
   `llm_usage`, never derived from `summaries.usage` (which is overwritten) or
   `runs.stats` (written at the end of a run).
6. `llm_usage` and `budget_periods` are never rewritten or pruned by the tool, so
   the history of spend and caps can be looked up at any time. The only copy of
   a period's spend is the ledger.

7. `items` rows exist only for an entry whose current summary was written by an LLM
   generator with a prompt that extracts items. Committing a `source_native` summary
   deletes them. Items and the `summaries` row are written in one transaction, so they
   always agree on the generator and prompt version. An entry that falls below the summary thresholds later (`skipped`) keeps its old generated sections and therefore its old items, as before; import deletes them with the summary it replaces.
8. No `item_links` row connects two items of the same entry.

### Migration `0006` (ADR-0025)

Creates `publications`. It changes no other table. The `digest.*` settings are code defaults.

### Migration `0005` (ADR-0024)

Creates `items`, `item_links` and their indexes. It changes no other table. The `sections`
kinds do not change: the `decisions` and `action_items` sections are rendered from items.
The `items.*` settings are code defaults, not rows. A later migration (reconcile
stage) adds `reconcile_queue` and `llm_usage.purpose`.

### Migration `0004` (ADR-0022)

Creates `discovered_links` and its index. It changes no other table: `entries.origin` is
text, so the new value `link` needs no schema change, and the folder settings live in
`accounts.config` and `sync_state`.

### Hash upgrade marker (ADR-0017)

Migration `0003` inserts the setting `summary.input_hash_version = 1` with
`INSERT OR IGNORE` and changes no table. The upgrade step (summarization.md) sets it
to `2`. A migration cannot read raw files, so the data upgrade is code gated by this
marker.
