# ADR-0025: Daily TODO digest and pluggable publishers

- Status: Proposed
- Date: 2026-12-23

## Context

`sb items --kind action --status open --mine` (ADR-0024) already answers "what are my
TODOs?", but only when somebody asks. The user wants today's TODOs to arrive without
asking: first in Slack, later in other places such as an Obsidian daily note.

Facts that shape the design:

- The items are in the catalog with owner, due date, status and a source URL. Building
  the list needs no LLM call.
- The tool has never written to a service. The Slack app requests only read scopes, and
  the manual says that the tool "only reads".
- A message that a user posts to their own DM does not notify them. A message from the
  app's bot user does.
- Slack sync ingests DMs. A digest that is ingested again would be summarized, and its
  lines would come back as new items.
- The `Notifier` trait (ADR-0011) is defined but has no implementation. Its input is an
  issue of the tool itself: an operational alert, sent once per issue.
- The catalog mixes accounts, possibly of different organizations. A Slack workspace is
  readable by its administrators under some plans.
- The default daily sync runs in the evening. A digest is useful in the morning.
- The tool runs on the user's computer, which may be asleep or off at the chosen time.

## Decision

1. **A digest is structured data, built once and rendered per destination.** `sb digest
   today` builds a `Digest` from the items in the catalog: deterministic, no LLM, no
   cost. It holds typed groups and items, not text.

2. **A new trait `Publisher` in `sb-kernel` delivers a `Digest`.** Each publisher renders
   for its own medium (Slack blocks, Markdown checkboxes, ...) and returns a reference to
   what it wrote. `Notifier` is not reused: alerts and content differ in input,
   frequency and audience. The first publisher is `slack_dm`. Destinations are chosen
   with the setting `digest.sinks` (a list, empty by default).

3. **Slack messages come from the app's bot user, to the DM between the bot and the
   user.** The bot is an identity and a token, not a process: the CLI makes outbound
   HTTPS calls and exits. There is no server, no public URL and no Socket Mode.
   - The existing Slack app gets a bot user with the bot scopes `chat:write` and
     `im:write`. The user scopes do not change.
   - The bot token (`slack.bot_token`) is a second, optional secret of the Slack account.
     Reading always uses the user token; posting always uses the bot token.
   - The DM is opened with `conversations.open`, and its channel ID is stored. Slack's
     documentation is ambiguous about where a message sent to a bare user ID appears.
   - The recipient is always the authenticated user of the same account. There is no
     setting for a channel or another person.

4. **Publishing is opt-in and explicit.** `sb digest today` only prints. Only `--publish`
   sends, and only to configured sinks. Agents reach the printing form; the skill tells
   them not to publish.

5. **Each destination names the accounts whose items it may receive.** There is no
   default: setup asks, and publishing without the list is a configuration error. This
   prevents text of one organization from being copied into another one's workspace by
   accident.

6. **At most one digest per kind, local day and destination.** A `publications` table
   claims the slot before sending. A definite failure can be retried. When it is unknown
   whether the message was delivered (a timeout after sending, a crash), it is **not**
   sent again automatically: `--force` is the user's decision. The table stores no
   message text.

7. **The digest is never ingested.** Slack sync always skips the stored digest DM, by
   channel ID, whatever `include_dms` and `exclude_bot_dms` say.

8. **An optional third scheduled job.** It runs `digest today --sync --publish`: a normal
   sync with a time limit, then the digest, even when the sync is incomplete. The
   message says how fresh the data is. The digest is always for the local day at the
   time of building; a missed day is never sent later.

9. **Uncertainty stays visible.** The digest never says that nothing is left to do
   without the coverage of ADR-0024, it counts stale items instead of hiding them, and it
   marks open items that have a possible resolution as "maybe done". It closes nothing.

10. **Deferred.** The `obsidian` publisher, other digest kinds (week, "waiting for"),
    buttons and replies in Slack (these need Socket Mode and a running process), updating
    a sent message, and merging the same TODO found in two sources.

Details are in [digest.md](../specs/digest.md).

## Consequences

- The tool writes to a service for the first time. The manual's statement that it only
  reads changes to: it reads, and posts only the digest that the user turned on, only
  to the user.
- Existing Slack users who want the digest update their app from the new manifest,
  reinstall it, and add the bot token. This can need approval by a workspace
  administrator. Users who do not want it change nothing.
- A leaked bot token allows posting as the bot and opening DMs, but not reading
  messages. It is stored like the other secrets (ADR-0003).
- Digest text is copied to Slack and falls under the retention of that workspace.
- The `slack_dm` notification sink of ADR-0011 can later use the same bot token and DM.
  Its ADR assumed `chat:write` for the user's own token; this ADR replaces that detail.
- The quality of the digest is that of the items. Work closed in another thread can stay
  listed until the reconcile stage of ADR-0024 exists.
- On a computer that is off, no digest is sent. Whether a late run happens depends on
  the scheduler (setup-and-scheduling.md).

## Alternatives considered

- **Post to the self-DM with the user token.** One token and one scope, but no
  notification, which defeats the purpose, and the messages look as if the user wrote
  them. Rejected.
- **An incoming webhook.** Simple, but tied to one channel chosen at installation, and it
  returns no message reference. Rejected.
- **Extend `Notifier`.** Would force an alert and a content type into one interface.
- **Let an agent or an MCP connector post.** Works today with the skill, but needs an
  agent session and LLM cost every morning, and is not deterministic.
- **Publish as a stage of `sb sync`.** Ties the digest to every sync, including the
  evening one and the deep one. Rejected in favour of a separate job.
- **Pass rendered Markdown to every sink.** Slack does not use standard Markdown, and a
  note needs checkboxes and stable markers. Rejected.
- **Retry until delivery is certain.** Slack documents no idempotency key for
  `chat.postMessage`, so this can post duplicates. Rejected.
