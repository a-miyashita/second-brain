# Digest and publishers

Related ADRs: 0003, 0009, 0011, 0024, 0025.

**Status: proposed, not implemented.** The other specs and the manual are updated in the
same change as the code ([Documents to update](#documents-to-update)).

`sb digest today` lists the user's open TODOs for today from the catalog and can publish
the list to configured destinations (sinks). The first sink is `slack_dm`.

```text
items (catalog) ─▶ build Digest (per sink) ─▶ Publisher::render ─▶ Publisher::publish
   sb-pipeline         no LLM, no network        pure                 network / file
```

## Command

```text
sb digest today [--publish] [--to SINK].. [--sync] [--force] [--json]
sb digest setup slack-dm --account <id> --from <id>[,<id>..]|all
sb digest status [--json]
```

| Form | Behaviour |
|---|---|
| `sb digest today` | Print the digest of all enabled accounts. No network, nothing recorded |
| `... --to slack_dm` | Preview: apply the sink's account list and print what it would send. Works before the sink is in `digest.sinks`. No network |
| `... --publish` | Send to every sink in `digest.sinks`, or only to those of `--to` |
| `... --sync` | First run a normal sync ("Sync first") |
| `... --force` | With `--publish`: send even if today's slot is `sent` or `unknown` |
| `sb digest setup slack-dm` | Read the bot token from a hidden prompt or stdin, check it, open the DM, store the settings and add `slack_dm` to `digest.sinks`. Sends nothing |
| `sb digest status` | The last publications per sink |

`--force` without `--publish`, and `--publish` with no sink, are usage errors (64).

| Exit code | Meaning |
|---|---|
| 0 | Printed; or every sink is `sent` or was already sent today |
| 1 | At least one sink did not deliver, or only the sync before it had problems |
| 2 | No sink delivered and at least one failed |
| 64 | Usage or configuration error, including `aliases.empty` |

"Already sent today" counts as delivered, so a second run of the job is quiet.

## Content

Items: `kind = action`, effective status `open`, owner is the user (`--mine`), at or above
`items.min_confidence`, from the allowed accounts. The rules of `sb items` apply
([items.md](items.md)).

*Today* is the local date in `digest.timezone` when the digest is built, which is after
the sync. Each item goes to the first group that matches:

| Order | Group | Rule | Shown |
|---|---|---|---|
| 1 | `today` | `due` = today | all, up to the group cap |
| 2 | `stale` | `stale` is true | the count only |
| 3 | `overdue` | `due` < today | oldest due first |
| 4 | `upcoming` | `due` within `digest.upcoming_days` after today | by due date |
| 5 | `undated` | no `due` | the newest `digest.undated_limit` |
| 6 | `later` | any other `due` | the count only |

- `overdue`, `today` and `upcoming` show at most `digest.group_limit` items each. A cut group
  ends with the number left out.
- Display order: `overdue`, `today`, `upcoming`, `undated`, then the counts.
- An item shows its text, due date, source title with a link to `cite_url`, and the
  account label when the digest covers more than one account. `evidence` is not sent.
- An item with candidate resolutions (items.md "Candidate pairs") is marked "maybe done"
  with a link to the best candidate. It stays in its group.
- The footer has the time of the last successful sync, the number of items hidden for low
  confidence, and how many entries of the last 7 days have no items (`coverage`).
- With no item to show, the digest is still sent: "No open TODOs found", with the
  footer. A missing message therefore means a failure, not an empty list.
- Labels follow `display.language`. Item text stays as stored.

Known limits: the same TODO found in Slack and in a meeting appears twice, and work closed
elsewhere stays listed.

## Types

In `sb-kernel` (no I/O):

```rust
pub struct Digest {
    pub kind: DigestKind,            // Today
    pub date: NaiveDate,             // local date
    pub language: String,            // for labels
    pub groups: Vec<DigestGroup>,    // kind, items, omitted
    pub counts: DigestCounts,        // stale, later, hidden_low_confidence
    pub freshness: DigestFreshness,  // last_sync_at, sync_problem, entries_without_items
}

#[async_trait]
pub trait Publisher: Send + Sync {
    fn name(&self) -> &'static str;
    /// Pure: what `publish` would write.
    fn render(&self, digest: &Digest) -> Rendered;
    /// `previous`: the reference stored for the same kind, day and sink, if any.
    async fn publish(
        &self,
        digest: &Digest,
        previous: Option<&PublishRef>,
    ) -> Result<PublishRef, PublishError>;
}
```

- `Rendered` has a `text` (for the terminal) and an optional JSON `payload`.
- `PublishRef` is opaque JSON owned by the publisher, e.g. `{"channel", "ts"}`.
- `PublishError`: `Auth`, `Config`, `Rejected` and `NotSent` mean that nothing was
  delivered. `Unknown` means that delivery cannot be ruled out.
- `previous` exists for sinks that replace their output, such as a file. `slack_dm`
  ignores it and posts a new message.

The builder is in `sb-pipeline` and uses `query_items` with an injected `Clock`.
`SlackDmPublisher` is in `sb-slack`. `sb-cli` creates publishers by name. No new crate.

## Settings

| Key | Default | Meaning |
|---|---|---|
| `digest.sinks` | `[]` | Sinks of `--publish` |
| `digest.timezone` | OS time zone | Defines "today" |
| `digest.upcoming_days` | `3` | Window of `upcoming` |
| `digest.group_limit` | `10` | Items shown per dated group |
| `digest.undated_limit` | `5` | Items shown in `undated` |
| `digest.sync_time_limit` | `"10m"` | Limit of `--sync` |
| `digest.slack_dm.account` | unset | Slack account whose bot posts, to its own user |
| `digest.slack_dm.source_accounts` | unset | Account IDs whose items may be sent, or `["*"]` for all, including accounts added later |

`digest.<sink>.source_accounts` is required: without it, publishing fails with
`digest.source_accounts_unset`. `setup` offers the only account when there is just one.

## Sink `slack_dm`

### Slack app

Additions to `assets/slack-app-manifest.yaml`:

```yaml
features:
  app_home:
    messages_tab_enabled: true
    messages_tab_read_only_enabled: true
  bot_user:
    display_name: second-brain
    always_online: false
oauth_config:
  scopes:
    bot:
      - chat:write
      - im:write
```

An existing app is updated from the new manifest and reinstalled. The user then copies the
**Bot User OAuth Token** (`xoxb-`). `REQUIRED_SCOPES` (user scopes) does not change, so users
without the digest see no new warning.

### Setup

1. Refuse a token that does not start with `xoxb-`.
2. `auth.test` with the bot token. Its `team_id` must equal that of the account's
   `identity`; otherwise `digest.workspace_mismatch`. Check the scopes.
3. `conversations.open` with `users` = the `user_id` of `identity`.
4. Store the secret `slack.bot_token` (scope `account:<id>`), the settings, and in the account
   `config` the key `digest_dm_channel` (read-only in the settings screen).

Nothing is stored when a step fails. The token is never a command-line argument.
Running setup again replaces the token.

### Message

- `chat.postMessage` (POST, JSON) to `digest_dm_channel`, with `blocks` and a `text` fallback
  that holds the title and the counts (this is what the notification shows).
- `unfurl_links` and `unfurl_media` are `false`.
- Item text and titles are untrusted. `&`, `<` and `>` are escaped, so that text such as
  `<!channel>` or a forged link stays text. Newlines become spaces. Only `https` URLs become
  links; a local path is shown as text.
- Slack limits are respected (50 blocks, 3000 characters per section): an item is cut at 300
  characters, and items that do not fit are added to the omitted count.

### Errors

The retry loop of `SlackClient::call` is for reads. Posting has its own:

| Result | Handling |
|---|---|
| Connection could not be established | Retry with backoff, then `NotSent` |
| HTTP 429 | Wait for `Retry-After`, retry, then `NotSent` |
| `ok: false`, auth codes | `Auth`. The account does **not** become `needs_reauth`: its user token is fine |
| `ok: false`, other codes | `Rejected` |
| Timeout or lost connection after sending, HTTP 5xx, unreadable answer | `Unknown`, no retry |

### Not ingesting the digest

`SlackSource` skips the conversation whose ID is `digest_dm_channel`, before every other
rule and in every path (listing, search results, queued items, links). Replies that the
user writes there are not ingested either. Removing the sink keeps the key, so old digests
stay excluded.

## Publications

Table `publications`, in the next free migration number:

| Column | Notes |
|---|---|
| `id` | INTEGER PK |
| `kind` | `today` |
| `local_date` | `YYYY-MM-DD` |
| `sink` | `slack_dm` |
| `status` | `sending`, `sent`, `failed`, `unknown` |
| `attempts` | |
| `external_ref` | JSON `PublishRef`, nullable |
| `item_count` | |
| `error` | Error code, no message text |
| `started_at`, `finished_at` | |

`UNIQUE (kind, local_date, sink)`.

1. In one transaction, claim the slot: insert the row as `sending`, or take over a `failed`
   one. A row in `sent`, `unknown` or `sending` is not taken; `sending` older than 10 minutes is
   first set to `unknown` (the process died).
2. Publish.
3. Store the result.

The claim makes two concurrent runs safe without the sync lock. `--force` also takes over
`sent` and `unknown`, never a fresh `sending`. The sinks are independent: one failure does not
stop the others.

A `failed` or `unknown` result opens the issue `digest.publish_failed` (error) or
`digest.delivery_unknown` (warning), with the sink's account. The next `sent` of that sink
resolves both. A run is recorded in `runs` with the command `digest`.

## Sync first

`--sync` runs the stages of a normal `sb sync` with `digest.sync_time_limit`, under the budget
caps. Then the digest is built **whatever the result was**:

- when the sync failed, was partial or hit its limit, the footer says so;
- when another sync holds the lock, wait for it up to the same limit, then use the catalog
  as it is;
- Ctrl+C or a termination signal ends the command without publishing (130).

## Scheduling

`sb setup schedule --digest-time HH:MM` registers a third job, `digest`;
`--no-digest` removes it. Without either option a registered digest job is kept. The
suggested time is 08:30. Command line:

```text
<abs path to second-brain> --home <abs home> digest today --sync --publish
```

It is rendered for each mechanism like the other jobs. When the computer was not running
at that time:

| Mechanism | Late run |
|---|---|
| Task Scheduler (`StartWhenAvailable`), systemd (`Persistent=true`) | Yes |
| launchd | After sleep, not after a shutdown |
| cron | No |

A late run sends the digest of the current day. Earlier days are not sent.

## Output

`--json`, schema `sb.digest/v1`. `items` have the shape of `sb items`.

```json
{"schema": "sb.digest/v1",
 "kind": "today", "date": "2026-12-23", "timezone": "Asia/Tokyo",
 "groups": [{"group": "overdue", "items": [], "omitted": 0}],
 "counts": {"stale": 4, "later": 2, "hidden_low_confidence": 1},
 "freshness": {"last_sync_at": "2026-12-22T23:31:00Z", "sync_problem": null,
               "entries_without_items": 7},
 "publications": [{"sink": "slack_dm", "status": "sent", "already_sent": false,
                   "error": null}]}
```

`publications` is empty without `--publish`. With several sinks, `groups` and `counts` are
those of the unfiltered digest. `sb digest status` uses `sb.digest-status/v1`.

## Doctor

| ID | Check | Severity |
|---|---|---|
| `digest.config` | Every sink is known and has its account, secret, DM channel and `source_accounts`; the accounts exist | error |
| `digest.recent` | With the job registered: today's or yesterday's digest was sent; no `unknown` slot | warning |
| `digest.online` (`--online`) | `auth.test` with the bot token; scopes present. Sends nothing | error |

`schedule.registered` covers the third job.

## Agents

The skill may use `sb digest today --json` for "what are my TODOs today?". It never uses
`--publish`, `--sync` or `sb digest setup`. The MCP server gets no publishing tool.

## Privacy

- Item text and titles are logged only at `trace`; at `info`, only the sink, the status and
  the counts.
- Setup prints the names of the accounts whose items will be sent, and the workspace that
  receives them.

## Later: sink `obsidian`

Not designed in detail. It checks the trait: `render` gives Markdown with `- [ ]` lines, and
`publish` replaces a block between two markers in `<vault>/<folder>/<date>.md`, writing a
temporary file and renaming it. Open question: how to keep boxes that the user has ticked
when the block is replaced. This probably needs a stable item identity (ADR-0024,
decision 9).

## Plan

Spikes (need a real workspace):

| # | Question | Result goes to |
|---|---|---|
| S-D1 | Does the bot's message arrive in the DM opened by `conversations.open` with `chat:write` and `im:write` only, and does it notify on desktop and mobile? Is the Messages tab needed? | Manifest |
| S-D2 | Does the user token see that DM under the same channel ID in `users.conversations`? | "Not ingesting the digest" |
| S-D3 | Does the user token stay the same when the app is reinstalled with bot scopes? | Setup steps, manual |

Tasks, each a small commit that keeps the tree green:

1. `sb-kernel`: `Digest` types, grouping as a pure function, `Publisher`.
2. `sb-pipeline`: the builder; `sb-cli`: `sb digest today` (print and `--json`), settings.
   Useful alone.
3. `sb-slack`: skip `digest_dm_channel`. Before any code can post.
4. `sb-store`: migration and `publications`.
5. `sb-slack`: posting client and `SlackDmPublisher`; manifest.
6. `sb-cli`: `--publish`, `--force`, `setup slack-dm`, `status`, issues, doctor.
7. `--sync`, then the scheduled job and its row in the setup screen.
8. Skill, manual.

Tests:

- Grouping: boundaries of each rule, a time zone where the UTC date differs, stale with a due
  date of today, limits, an empty digest.
- Account filter: an item of a non-listed account never reaches the payload.
- Rendering: escaping of `<!channel>` and `|`, long text, more than 50 blocks, `ja` and `en`.
- Posting (`wiremock`): each row of the error table, and that `Unknown` causes exactly one
  request.
- Slot: second run, retry after `failed`, no retry after `unknown`, an old `sending`, two
  connections at once, `--force`.
- Source: the digest DM is skipped with `exclude_bot_dms = false`.
- Scheduler: rendering with and without the third job for each mechanism.

## Documents to update

| Document | Change |
|---|---|
| ADR-0011 | Amendment: the `slack_dm` sink uses the bot token and DM of ADR-0025 |
| [cli.md](cli.md) | Commands and exit codes |
| [data-model.md](data-model.md) | `publications`, `slack.bot_token`, `digest_dm_channel`. It names migration `0006` for the reconcile stage, as do [items.md](items.md) and [items-plan.md](items-plan.md): the feature that ships second takes the next number |
| [architecture.md](architecture.md) | `Publisher`, `Digest` |
| [accounts-and-auth.md](accounts-and-auth.md) | "Not a bot token" applies to reading |
| [source-slack.md](source-slack.md) | The skipped DM; "Slack itself is only read" |
| [setup-and-scheduling.md](setup-and-scheduling.md), [doctor.md](doctor.md), [agent-integration.md](agent-integration.md) | The third job, checks, skill rule |
| `manuals/en/` | `concepts.md` ("It only reads"), `slack-account.md`, `settings.md`, `commands.md`, and a guide for the digest |
