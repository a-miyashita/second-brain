# TODO digest

The digest is a short list of your open TODOs for today. The tool finds the TODOs in your
Slack conversations, meeting notes and documents when it writes the summaries. You can read
the list in the terminal. The tool can also send it to you in Slack every morning.

## Show the digest

```sh
$ sb digest today
```

This command sends nothing. The list has these groups:

| Group | Content |
|---|---|
| Overdue | The due date is in the past |
| Due today | The due date is today |
| Coming up | The due date is in the next 3 days |
| No due date | The 5 newest TODOs without a due date |

The last lines tell you how many TODOs are not in the list, and when the last sync was.
"Maybe done" marks a TODO when a later entry looks like its result. Open the link to check.

**Note:** The list can be incomplete. A TODO is in the list only if the tool found it in an
entry. The tool also does not see that you finished a task somewhere else.

## Get the digest in Slack

A small bot in your own Slack app sends you a direct message. The bot runs on your
computer only while it sends. Nothing stays running, and nobody else gets the message.

### 1. Update the Slack app

If you created the app from the current manifest, go to step 2. If your app is older:

1. Open <https://api.slack.com/apps> and choose your app.
2. Open **App Manifest**. Replace the text with the content of the file
   `assets/slack-app-manifest.yaml` from the repository, and save it.
3. Open **Install App** and install the app again.

If the sync reports a login problem after this, copy the **User OAuth Token** again and run
`sb auth login <account>`.

### 2. Connect the bot

Open **OAuth & Permissions** in your Slack app. Copy the **Bot User OAuth Token**. It starts
with `xoxb-`. Then run:

```sh
$ sb digest setup slack-dm --account acme-slack --from acme-slack,work-google
```

Paste the token at the hidden prompt.

- `--account` is the Slack account that gets the message.
- `--from` lists the accounts whose TODOs can be in the message. `all` means all accounts,
  also accounts that you add later.

**Warning:** The administrators of a Slack workspace may be able to read direct messages. Do
not send the TODOs of one company to the Slack workspace of another company.

### 3. Check and send

```sh
$ sb digest today --to slack_dm
$ sb digest today --publish
```

The first command shows what the tool would send. The second command sends it. The tool sends
one digest each day. Use `--publish --force` to send it again.

### 4. Send it every morning

```sh
$ sb setup schedule --digest-time 08:30
```

The job first collects new data for at most 10 minutes, and then sends the digest. If the sync
fails, you still get the digest, and its last lines tell you about the problem. If there is no
open TODO, you get a message that says so.

If your computer is off at that time, Windows and systemd send the digest when the computer
starts again. Cron does not do this.

To stop the job:

```sh
$ sb setup schedule --no-digest
```

## If no message arrives

Run these commands:

```sh
$ sb digest status
$ sb doctor --online
```

| Status | Meaning |
|---|---|
| `sent` | Slack accepted the message |
| `failed` | Slack did not get the message. The next run tries again |
| `unknown` | The connection broke while the tool was sending. Look in Slack first. If there is no message, run `sb digest today --publish --force` |

The tool never reads the direct message with the bot, so your digest does not become a new
entry. It does not read your answers there.
