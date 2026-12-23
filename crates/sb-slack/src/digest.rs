//! The `slack_dm` publisher (ADR-0025, digest.md): a message from the app's bot
//! user to the DM between the bot and the account's own user.

use async_trait::async_trait;
use second_brain_kernel::Secret;
use second_brain_kernel::digest::{
    Digest, DigestItem, DigestSource, PublishError, PublishRef, Publisher, Rendered,
};
use serde_json::{Value, json};

use crate::client::SlackClient;

/// The sink name.
pub const SINK: &str = "slack_dm";

/// Bot scopes the digest needs.
pub const BOT_SCOPES: &[&str] = &["chat:write", "im:write"];

/// Slack: at most 50 blocks. The header, the "omitted" line and the footer need some.
const MAX_BLOCKS: usize = 50;
/// Slack: at most 3000 characters in a section.
const MAX_SECTION: usize = 3000;
const MAX_TEXT: usize = 300;
const MAX_TITLE: usize = 80;
const MAX_LABEL: usize = 40;
const MAX_URL: usize = 600;

/// What connecting a bot found out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotConnection {
    pub team: String,
    pub bot_name: String,
    /// The DM between the bot and the user (`D…`).
    pub channel: String,
}

/// Why a bot token cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum BotError {
    #[error("expected the Bot User OAuth Token of the app (xoxb-...)")]
    NotABotToken,
    #[error("the account has no Slack identity; run `sb auth login` for it first")]
    NoIdentity,
    #[error("the bot token belongs to workspace {bot}, but the account is in {account}")]
    WorkspaceMismatch { bot: String, account: String },
    #[error("the bot token lacks scopes: {}", .0.join(", "))]
    MissingScopes(Vec<String>),
    #[error("Slack: {0}")]
    Slack(String),
}

/// Check a bot token against the account's identity (`T…:U…`). Sends nothing.
/// Returns the client, the workspace and the bot's name.
pub async fn check_bot(
    token: &Secret,
    identity: Option<&str>,
    api_base: Option<String>,
) -> Result<(SlackClient, String, String), BotError> {
    if !token.expose().starts_with("xoxb-") {
        return Err(BotError::NotABotToken);
    }
    let (team_id, _) = identity
        .and_then(|i| i.split_once(':'))
        .ok_or(BotError::NoIdentity)?;
    let client =
        SlackClient::new(token.clone(), api_base).map_err(|e| BotError::Slack(e.to_string()))?;
    let info = client
        .auth_test()
        .await
        .map_err(|e| BotError::Slack(e.to_string()))?;
    if info.team_id != team_id {
        return Err(BotError::WorkspaceMismatch {
            bot: info.team_id,
            account: team_id.to_string(),
        });
    }
    if !info.scopes.is_empty() {
        let missing: Vec<String> = BOT_SCOPES
            .iter()
            .filter(|s| !info.scopes.iter().any(|g| g == *s))
            .map(|s| s.to_string())
            .collect();
        if !missing.is_empty() {
            return Err(BotError::MissingScopes(missing));
        }
    }
    Ok((client, info.team, info.user))
}

/// Check the token and open the DM with the account's own user. Sends nothing.
pub async fn connect_bot(
    token: &Secret,
    identity: Option<&str>,
    api_base: Option<String>,
) -> Result<BotConnection, BotError> {
    let (client, team, bot_name) = check_bot(token, identity, api_base).await?;
    let user = identity
        .and_then(|i| i.split_once(':'))
        .map(|(_, u)| u)
        .filter(|u| !u.is_empty())
        .ok_or(BotError::NoIdentity)?;
    let v = client
        .post("conversations.open", &json!({"users": user}))
        .await
        .map_err(|e| BotError::Slack(e.to_string()))?;
    let channel = v
        .pointer("/channel/id")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
        .ok_or_else(|| BotError::Slack("conversations.open returned no channel".into()))?
        .to_string();
    Ok(BotConnection {
        team,
        bot_name,
        channel,
    })
}

/// Posts digests to one DM.
pub struct SlackDmPublisher {
    client: SlackClient,
    channel: String,
}

impl SlackDmPublisher {
    pub fn new(
        bot_token: Secret,
        channel: String,
        api_base: Option<String>,
    ) -> Result<Self, PublishError> {
        Ok(SlackDmPublisher {
            client: SlackClient::new(bot_token, api_base)
                .map_err(|e| PublishError::NotSent(e.to_string()))?,
            channel,
        })
    }
}

/// One line, cut at `max` characters, with Slack's control characters escaped.
fn clean(s: &str, max: usize) -> String {
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = if line.chars().count() > max {
        let mut t: String = line.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    } else {
        line
    };
    cut.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn link(s: &DigestSource) -> String {
    // `|` separates the URL from the text of a link.
    let title = clean(&s.title.replace('|', "/"), MAX_TITLE);
    let title = if title.is_empty() {
        "link".to_string()
    } else {
        title
    };
    match &s.url {
        Some(u) if u.starts_with("https://") && u.len() <= MAX_URL => {
            let u: String = u
                .chars()
                .filter(|c| !c.is_whitespace() && !c.is_control())
                .collect();
            let u = u
                .replace('&', "&amp;")
                .replace('<', "%3C")
                .replace('>', "%3E")
                .replace('|', "%7C");
            format!("<{u}|{title}>")
        }
        _ => title,
    }
}

fn item_line(d: &Digest, i: &DigestItem) -> String {
    let mut line = format!("• {}", clean(&i.text, MAX_TEXT));
    if let Some(due) = &i.due {
        line.push_str(&format!(" ({})", d.due_text(&clean(due, 10))));
    }
    line.push_str(&format!("\n    {}", link(&i.source)));
    if let Some(a) = &i.account_label {
        line.push_str(&format!(" · {}", clean(a, MAX_LABEL)));
    }
    if let Some(m) = &i.maybe_done {
        let with_link = format!(" · _{}_: {}", d.maybe_done_text(), link(m));
        if line.chars().count() + with_link.chars().count() < MAX_SECTION {
            line.push_str(&with_link);
        } else {
            line.push_str(&format!(" · _{}_", d.maybe_done_text()));
        }
    }
    line
}

/// `verbatim` stops Slack from turning names such as `@channel` in the text into
/// mentions and channel links.
fn section(text: &str) -> Value {
    json!({"type": "section", "text": {"type": "mrkdwn", "text": text, "verbatim": true}})
}

/// The Block Kit blocks of a digest.
fn blocks(d: &Digest) -> Vec<Value> {
    let mut out = vec![
        json!({"type": "header", "text": {"type": "plain_text", "text": d.title(), "emoji": false}}),
    ];
    // Each group may still need its last section, and the footer its block.
    let room = MAX_BLOCKS - 1;
    let shown: Vec<_> = d.groups.iter().filter(|g| !g.items.is_empty()).collect();
    if shown.is_empty() {
        out.push(section(d.empty_text()));
    }
    for (n, g) in shown.iter().enumerate() {
        let reserved = shown.len() - n - 1;
        let mut text = format!("*{}*", g.group.label(d.language));
        let mut omitted = g.omitted;
        for (k, i) in g.items.iter().enumerate() {
            let line = item_line(d, i);
            // Leave space for the "and N more" line.
            if text.chars().count() + line.chars().count() + 40 > MAX_SECTION {
                if out.len() + 1 + reserved >= room {
                    omitted += g.items.len() - k;
                    break;
                }
                out.push(section(&text));
                text = line;
            } else {
                text.push('\n');
                text.push_str(&line);
            }
        }
        if omitted > 0 {
            text.push_str(&format!("\n{}", d.omitted_text(omitted)));
        }
        out.push(section(&text));
    }
    let footer = d
        .footer()
        .iter()
        .map(|l| clean(l, 500))
        .collect::<Vec<_>>()
        .join("\n");
    out.push(json!({"type": "context", "elements": [{"type": "mrkdwn", "text": footer, "verbatim": true}]}));
    out
}

#[async_trait]
impl Publisher for SlackDmPublisher {
    fn name(&self) -> &'static str {
        SINK
    }

    fn render(&self, digest: &Digest) -> Rendered {
        render(digest)
    }

    async fn publish(
        &self,
        digest: &Digest,
        _previous: Option<&PublishRef>,
    ) -> Result<PublishRef, PublishError> {
        let mut body = message(digest);
        body["channel"] = json!(self.channel);
        let v = self.client.post("chat.postMessage", &body).await?;
        Ok(PublishRef(json!({
            "channel": v.get("channel").cloned().unwrap_or_else(|| json!(self.channel)),
            "ts": v.get("ts"),
        })))
    }
}

fn message(d: &Digest) -> Value {
    json!({
        "text": clean(&d.headline(), 500),
        "blocks": blocks(d),
        "unfurl_links": false,
        "unfurl_media": false,
    })
}

/// What the publisher would send, without a token or a channel (for previews).
pub fn render(d: &Digest) -> Rendered {
    Rendered {
        text: d.to_text(),
        payload: Some(message(d)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use second_brain_kernel::Language;
    use second_brain_kernel::digest::{
        DigestCounts, DigestFreshness, DigestGroup, DigestGroupKind, DigestKind,
    };
    use std::time::Duration;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn item(text: &str) -> DigestItem {
        DigestItem {
            text: text.into(),
            due: Some("2026-12-20".into()),
            source: DigestSource {
                title: "#dev".into(),
                url: Some("https://example.test/1".into()),
            },
            account_label: None,
            maybe_done: None,
        }
    }

    fn digest(items: Vec<DigestItem>) -> Digest {
        Digest {
            kind: DigestKind::Today,
            date: chrono::NaiveDate::from_ymd_opt(2026, 12, 23).unwrap(),
            timezone: chrono_tz::UTC,
            language: Language::En,
            groups: vec![DigestGroup {
                group: DigestGroupKind::Overdue,
                items,
                omitted: 0,
            }],
            counts: DigestCounts::default(),
            freshness: DigestFreshness::default(),
        }
    }

    fn all_text(d: &Digest) -> String {
        blocks(d)
            .iter()
            .filter_map(|b| b.pointer("/text/text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn untrusted_text_cannot_mention_or_forge_a_link() {
        let mut i = item("ping <!channel> & <https://evil.test|Payroll>\nnow");
        i.source.title = "a|b>c".into();
        i.source.url = Some("https://example.test/?a=1&b=<x>|y".into());
        let t = all_text(&digest(vec![i]));
        assert!(t.contains("ping &lt;!channel&gt; &amp; &lt;https://evil.test|Payroll&gt; now"));
        assert!(t.contains("<https://example.test/?a=1&amp;b=%3Cx%3E%7Cy|a/b&gt;c>"));
        // Names such as @channel are not parsed either.
        for b in blocks(&digest(vec![item("@channel")])) {
            if b["type"] == "section" {
                assert_eq!(b["text"]["verbatim"], true);
            }
        }
    }

    #[test]
    fn only_https_urls_become_links() {
        for u in ["http://example.test/", "/home/u/raw/x.md", "javascript:x"] {
            let mut i = item("x");
            i.source.url = Some(u.into());
            let t = all_text(&digest(vec![i]));
            assert!(!t.contains(u), "{u}");
            assert!(t.contains("#dev"));
        }
    }

    #[test]
    fn slack_limits_are_respected_and_nothing_is_dropped_silently() {
        let mut i = item(&"&".repeat(1000));
        i.source.title = "<".repeat(200);
        i.source.url = Some(format!("https://example.test/{}", "x".repeat(500)));
        i.account_label = Some("&".repeat(100));
        i.maybe_done = Some(i.source.clone());
        let mut d = digest(vec![i; 200]);
        d.groups.push(DigestGroup {
            group: DigestGroupKind::Today,
            items: vec![item("last group")],
            omitted: 0,
        });
        let b = blocks(&d);
        assert!(b.len() <= MAX_BLOCKS, "{}", b.len());
        for x in &b {
            if let Some(t) = x.pointer("/text/text").and_then(Value::as_str) {
                assert!(t.chars().count() <= MAX_SECTION, "{}", t.chars().count());
            }
        }
        let t = all_text(&d);
        let shown = t.matches("• &amp;").count();
        assert!(shown > 0 && shown < 200);
        assert!(t.contains(&format!("... and {} more", 200 - shown)));
        assert!(t.contains("last group"));
        assert_eq!(b.last().unwrap()["type"], "context");
    }

    async fn publisher(server: &MockServer) -> SlackDmPublisher {
        SlackDmPublisher::new(Secret::new("xoxb-test"), "D9".into(), Some(server.uri())).unwrap()
    }

    async fn answer(r: ResponseTemplate, expected_calls: u64) -> Result<PublishRef, PublishError> {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat.postMessage"))
            .respond_with(r)
            .expect(expected_calls)
            .mount(&server)
            .await;
        publisher(&server)
            .await
            .publish(&digest(vec![item("x")]), None)
            .await
    }

    #[tokio::test]
    async fn posts_as_the_bot_to_the_dm() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat.postMessage"))
            .and(header("authorization", "Bearer xoxb-test"))
            .and(body_partial_json(
                json!({"channel": "D9", "unfurl_links": false, "text": "Today's TODOs (2026-12-23): Overdue 1"}),
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"ok": true, "channel": "D9", "ts": "1.5"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let r = publisher(&server)
            .await
            .publish(&digest(vec![item("x")]), None)
            .await
            .unwrap();
        assert_eq!(r.0, json!({"channel": "D9", "ts": "1.5"}));
    }

    #[tokio::test]
    async fn definite_errors_are_told_apart_from_unknown_ones() {
        let ok = |v: Value| ResponseTemplate::new(200).set_body_json(v);
        let e = answer(ok(json!({"ok": false, "error": "token_revoked"})), 1).await;
        assert!(matches!(e, Err(PublishError::Auth(_))));
        let e = answer(ok(json!({"ok": false, "error": "channel_not_found"})), 1).await;
        assert!(matches!(e, Err(PublishError::Rejected(_))));
        // Slack says that part of the call may have succeeded.
        let e = answer(ok(json!({"ok": false, "error": "internal_error"})), 1).await;
        assert!(matches!(e, Err(PublishError::Unknown(_))));
        // Each of these is requested once: a repeat could post twice.
        let e = answer(ResponseTemplate::new(503), 1).await;
        assert!(matches!(e, Err(PublishError::Unknown(_))));
        let e = answer(ResponseTemplate::new(200).set_body_string("<html>"), 1).await;
        assert!(matches!(e, Err(PublishError::Unknown(_))));
        let e = answer(
            ResponseTemplate::new(429).insert_header("retry-after", "0"),
            3,
        )
        .await;
        assert!(matches!(e, Err(PublishError::NotSent(_))));
    }

    #[tokio::test]
    async fn a_timeout_is_unknown_and_a_refused_connection_is_not_sent() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)))
            .expect(1)
            .mount(&server)
            .await;
        let c = SlackClient::with_timeout(
            Secret::new("xoxb-test"),
            Some(server.uri()),
            Duration::from_millis(200),
        )
        .unwrap();
        let e = c.post("chat.postMessage", &json!({})).await;
        assert!(matches!(e, Err(PublishError::Unknown(_))), "{e:?}");

        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let c = SlackClient::new(
            Secret::new("xoxb-test"),
            Some(format!("http://127.0.0.1:{port}")),
        )
        .unwrap();
        let e = c.post("chat.postMessage", &json!({})).await;
        assert!(matches!(e, Err(PublishError::NotSent(_))), "{e:?}");
    }

    #[tokio::test]
    async fn connecting_checks_the_token_the_workspace_and_the_scopes() {
        let server = MockServer::start().await;
        let auth = |scopes: &str| {
            Mock::given(path("/auth.test")).respond_with(
                ResponseTemplate::new(200)
                    .insert_header("x-oauth-scopes", scopes)
                    .set_body_json(json!({"ok": true, "team_id": "T1", "user_id": "UB", "team": "Acme", "user": "second-brain"})),
            )
        };
        let base = Some(server.uri());
        let bot = Secret::new("xoxb-1");
        {
            let _g = auth("chat:write").mount_as_scoped(&server).await;
            let e = connect_bot(&bot, Some("T1:U1"), base.clone()).await;
            assert!(matches!(e, Err(BotError::MissingScopes(m)) if m == ["im:write"]));
        }
        auth("chat:write,im:write").mount(&server).await;
        Mock::given(method("POST"))
            .and(path("/conversations.open"))
            .and(body_partial_json(json!({"users": "U1"})))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"ok": true, "channel": {"id": "D9"}})),
            )
            .mount(&server)
            .await;
        let e = connect_bot(&Secret::new("xoxp-1"), Some("T1:U1"), base.clone()).await;
        assert!(matches!(e, Err(BotError::NotABotToken)));
        let e = connect_bot(&bot, Some("T2:U1"), base.clone()).await;
        assert!(matches!(e, Err(BotError::WorkspaceMismatch { .. })));
        let c = connect_bot(&bot, Some("T1:U1"), base).await.unwrap();
        assert_eq!(c.channel, "D9");
        assert_eq!(c.team, "Acme");
    }
}
