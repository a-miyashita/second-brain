//! The digest and its publishers (ADR-0025, digest.md). Pure: grouping and the
//! plain text rendering. Publishers live next to the client of their service.

use async_trait::async_trait;
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kinds::Language;

/// What a digest is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestKind {
    /// Open TODOs of the user, seen from one local day.
    Today,
}

impl DigestKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DigestKind::Today => "today",
        }
    }
}

/// A group of items that is shown, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestGroupKind {
    Overdue,
    Today,
    Upcoming,
    Undated,
}

impl DigestGroupKind {
    pub const ALL: [DigestGroupKind; 4] = [
        DigestGroupKind::Overdue,
        DigestGroupKind::Today,
        DigestGroupKind::Upcoming,
        DigestGroupKind::Undated,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        match (lang, self) {
            (Language::En, DigestGroupKind::Overdue) => "Overdue",
            (Language::En, DigestGroupKind::Today) => "Due today",
            (Language::En, DigestGroupKind::Upcoming) => "Coming up",
            (Language::En, DigestGroupKind::Undated) => "No due date (newest)",
            (Language::Ja, DigestGroupKind::Overdue) => "期限切れ",
            (Language::Ja, DigestGroupKind::Today) => "今日が期限",
            (Language::Ja, DigestGroupKind::Upcoming) => "もうすぐ期限",
            (Language::Ja, DigestGroupKind::Undated) => "期限なし（新しい順）",
        }
    }
}

/// Where an open item goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Shown(DigestGroupKind),
    /// Only counted: nothing happened around it for a long time.
    Stale,
    /// Only counted: due after the upcoming window.
    Later,
}

/// Place an open item (digest.md "Content"). `due` is a `YYYY-MM-DD`; an
/// unreadable one counts as no due date.
pub fn place(due: Option<&str>, stale: bool, today: NaiveDate, upcoming_days: u32) -> Placement {
    let due = due.and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    if due == Some(today) {
        return Placement::Shown(DigestGroupKind::Today);
    }
    if stale {
        return Placement::Stale;
    }
    match due {
        None => Placement::Shown(DigestGroupKind::Undated),
        Some(d) if d < today => Placement::Shown(DigestGroupKind::Overdue),
        Some(d) if (d - today).num_days() <= i64::from(upcoming_days) => {
            Placement::Shown(DigestGroupKind::Upcoming)
        }
        Some(_) => Placement::Later,
    }
}

/// A source shown with an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestSource {
    pub title: String,
    /// `https` URL, or `None` when the source has no web address.
    pub url: Option<String>,
}

/// One TODO.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestItem {
    pub text: String,
    pub due: Option<String>,
    pub source: DigestSource,
    /// Set when the digest covers more than one account.
    pub account_label: Option<String>,
    /// The best candidate resolution: the item may be done already.
    pub maybe_done: Option<DigestSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestGroup {
    pub group: DigestGroupKind,
    pub items: Vec<DigestItem>,
    /// Items of the group left out by its limit.
    pub omitted: usize,
}

/// Items that are counted, not shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct DigestCounts {
    pub stale: usize,
    pub later: usize,
    pub hidden_low_confidence: usize,
}

/// What went wrong with the sync that ran just before the digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncProblem {
    Failed,
    Partial,
    /// The time limit (or a budget cap) stopped it.
    StoppedByLimit,
    /// Another sync was still running.
    Locked,
}

impl SyncProblem {
    fn label(self, lang: Language) -> &'static str {
        match (lang, self) {
            (Language::En, SyncProblem::Failed) => "The sync before this digest failed.",
            (Language::En, SyncProblem::Partial) => "The sync before this digest had problems.",
            (Language::En, SyncProblem::StoppedByLimit) => {
                "The sync before this digest stopped at a limit."
            }
            (Language::En, SyncProblem::Locked) => {
                "Another sync was running, so its data may be missing."
            }
            (Language::Ja, SyncProblem::Failed) => "直前の同期に失敗しました。",
            (Language::Ja, SyncProblem::Partial) => "直前の同期で一部に問題がありました。",
            (Language::Ja, SyncProblem::StoppedByLimit) => {
                "直前の同期は上限に達して途中で止まりました。"
            }
            (Language::Ja, SyncProblem::Locked) => {
                "別の同期が実行中だったため、最新のデータが含まれない可能性があります。"
            }
        }
    }
}

/// How complete and how fresh the data is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct DigestFreshness {
    #[serde(serialize_with = "ts_opt")]
    pub last_sync_at: Option<DateTime<Utc>>,
    pub sync_problem: Option<SyncProblem>,
    /// Entries of the last 7 days that cannot produce items.
    pub entries_without_items: u64,
}

fn ts_opt<S: serde::Serializer>(t: &Option<DateTime<Utc>>, s: S) -> Result<S::Ok, S::Error> {
    t.map(crate::util::ts).serialize(s)
}

/// A digest, ready to be rendered by any publisher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Digest {
    pub kind: DigestKind,
    /// The local date.
    pub date: NaiveDate,
    /// Time zone of `date` and of the times shown.
    pub timezone: chrono_tz::Tz,
    pub language: Language,
    /// Every group in display order, empty ones included.
    pub groups: Vec<DigestGroup>,
    pub counts: DigestCounts,
    pub freshness: DigestFreshness,
}

impl Digest {
    pub fn shown(&self) -> usize {
        self.groups.iter().map(|g| g.items.len()).sum()
    }

    pub fn title(&self) -> String {
        match self.language {
            Language::En => format!("Today's TODOs ({})", self.date.format("%Y-%m-%d")),
            Language::Ja => {
                let day = ["月", "火", "水", "木", "金", "土", "日"]
                    [self.date.weekday().num_days_from_monday() as usize];
                format!(
                    "今日の TODO（{}/{} {day}）",
                    self.date.month(),
                    self.date.day()
                )
            }
        }
    }

    /// One line for a notification: the title and the size of each group.
    pub fn headline(&self) -> String {
        let parts: Vec<String> = self
            .groups
            .iter()
            .filter(|g| !g.items.is_empty())
            .map(|g| {
                format!(
                    "{} {}",
                    g.group.label(self.language),
                    g.items.len() + g.omitted
                )
            })
            .collect();
        if parts.is_empty() {
            format!("{}: {}", self.title(), self.empty_text())
        } else {
            format!("{}: {}", self.title(), parts.join(" / "))
        }
    }

    /// Shown when no item is. Says what was found, not that nothing is left to do.
    pub fn empty_text(&self) -> &'static str {
        match self.language {
            Language::En => "No open TODOs found to show.",
            Language::Ja => "表示する未完了の TODO は見つかりませんでした。",
        }
    }

    pub fn omitted_text(&self, n: usize) -> String {
        match self.language {
            Language::En => format!("... and {n} more"),
            Language::Ja => format!("…ほか {n} 件"),
        }
    }

    pub fn due_text(&self, due: &str) -> String {
        match self.language {
            Language::En => format!("due {due}"),
            Language::Ja => format!("期限 {due}"),
        }
    }

    pub fn maybe_done_text(&self) -> &'static str {
        match self.language {
            Language::En => "maybe done",
            Language::Ja => "完了済みかも",
        }
    }

    /// The closing lines: counts, freshness and coverage.
    pub fn footer(&self) -> Vec<String> {
        let (c, f) = (&self.counts, &self.freshness);
        let ja = self.language == Language::Ja;
        let mut out = Vec::new();
        let mut counts = Vec::new();
        let mut count = |n: usize, en: &str, jp: &str| {
            if n > 0 {
                counts.push(if ja {
                    format!("{jp} {n} 件")
                } else {
                    format!("{n} {en}")
                });
            }
        };
        count(
            c.stale,
            "without activity for a long time",
            "長期間動きのない TODO",
        );
        count(c.later, "due later", "期限が先の TODO");
        count(
            c.hidden_low_confidence,
            "uncertain",
            "確度が低く省いた TODO",
        );
        if !counts.is_empty() {
            out.push(if ja {
                format!("ほかに {}", counts.join("、"))
            } else {
                format!("Not shown: {}", counts.join(", "))
            });
        }
        out.push(match f.last_sync_at {
            Some(t) => {
                let t = t.with_timezone(&self.timezone).format("%Y-%m-%d %H:%M");
                if ja {
                    format!("最終同期 {t}")
                } else {
                    format!("Last sync {t}")
                }
            }
            None if ja => "同期の記録がありません。".into(),
            None => "No finished sync is recorded.".into(),
        });
        if let Some(p) = f.sync_problem {
            out.push(p.label(self.language).into());
        }
        if f.entries_without_items > 0 {
            let n = f.entries_without_items;
            out.push(if ja {
                format!(
                    "直近 7 日の {n} 件は TODO を抽出できていないため、漏れがある可能性があります。"
                )
            } else {
                format!(
                    "{n} entries of the last 7 days have no extracted items, so TODOs may be missing."
                )
            });
        }
        out
    }

    /// Plain text for a terminal.
    pub fn to_text(&self) -> String {
        let mut out = vec![self.title()];
        if self.shown() == 0 {
            out.push(String::new());
            out.push(self.empty_text().into());
        }
        for g in self.groups.iter().filter(|g| !g.items.is_empty()) {
            out.push(String::new());
            out.push(g.group.label(self.language).into());
            for i in &g.items {
                let mut line = format!("- {}", i.text);
                if let Some(d) = &i.due {
                    line.push_str(&format!(" ({})", self.due_text(d)));
                }
                out.push(line);
                let mut src = i.source.title.clone();
                if let Some(a) = &i.account_label {
                    src.push_str(&format!(" · {a}"));
                }
                if let Some(u) = &i.source.url {
                    src.push_str(&format!(" · {u}"));
                }
                out.push(format!("    {src}"));
                if let Some(m) = &i.maybe_done {
                    let url = m.url.as_ref().map(|u| format!(" · {u}"));
                    out.push(format!(
                        "    ? {}: {}{}",
                        self.maybe_done_text(),
                        m.title,
                        url.unwrap_or_default()
                    ));
                }
            }
            if g.omitted > 0 {
                out.push(format!("  {}", self.omitted_text(g.omitted)));
            }
        }
        out.push(String::new());
        out.extend(self.footer());
        out.join("\n")
    }
}

/// What a publisher would write.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Rendered {
    /// For the terminal.
    pub text: String,
    /// The body for the service, when it is structured.
    pub payload: Option<Value>,
}

/// A publisher's own reference to what it wrote (opaque to everyone else).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublishRef(pub Value);

/// Why a digest was not (or may not have been) delivered.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PublishError {
    #[error("not configured: {0}")]
    Config(String),
    #[error("authentication failed: {0}")]
    Auth(String),
    #[error("rejected by the service: {0}")]
    Rejected(String),
    #[error("could not be sent: {0}")]
    NotSent(String),
    /// Delivery cannot be ruled out, so it must not be repeated automatically.
    #[error("it is unknown whether it was delivered: {0}")]
    Unknown(String),
}

impl PublishError {
    /// A stable code, safe to store and to show.
    pub fn code(&self) -> &'static str {
        match self {
            PublishError::Config(_) => "config",
            PublishError::Auth(_) => "auth",
            PublishError::Rejected(_) => "rejected",
            PublishError::NotSent(_) => "not_sent",
            PublishError::Unknown(_) => "unknown",
        }
    }
}

/// Delivers digests to one destination (ADR-0025).
#[async_trait]
pub trait Publisher: Send + Sync {
    /// The sink name used in `digest.sinks`.
    fn name(&self) -> &'static str;

    /// What `publish` would write. Pure.
    fn render(&self, digest: &Digest) -> Rendered;

    /// Write the digest. `previous` is the reference stored for the same kind,
    /// day and sink, for publishers that replace their output.
    async fn publish(
        &self,
        digest: &Digest,
        previous: Option<&PublishRef>,
    ) -> Result<PublishRef, PublishError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn placement_rules() {
        use DigestGroupKind::*;
        let today = d("2026-12-23");
        let p = |due: Option<&str>, stale| place(due, stale, today, 3);
        assert_eq!(p(Some("2026-12-23"), false), Placement::Shown(Today));
        assert_eq!(p(Some("2026-12-23"), true), Placement::Shown(Today));
        assert_eq!(p(Some("2026-12-22"), false), Placement::Shown(Overdue));
        assert_eq!(p(Some("2026-12-22"), true), Placement::Stale);
        assert_eq!(p(Some("2026-12-24"), false), Placement::Shown(Upcoming));
        assert_eq!(p(Some("2026-12-26"), false), Placement::Shown(Upcoming));
        assert_eq!(p(Some("2026-12-27"), false), Placement::Later);
        assert_eq!(p(None, false), Placement::Shown(Undated));
        assert_eq!(p(None, true), Placement::Stale);
        assert_eq!(p(Some("soon"), false), Placement::Shown(Undated));
        assert_eq!(place(Some("2026-12-24"), false, today, 0), Placement::Later);
    }

    fn sample(language: Language) -> Digest {
        Digest {
            kind: DigestKind::Today,
            date: d("2026-12-23"),
            timezone: chrono_tz::Asia::Tokyo,
            language,
            groups: DigestGroupKind::ALL
                .into_iter()
                .map(|group| DigestGroup {
                    group,
                    items: vec![],
                    omitted: 0,
                })
                .collect(),
            counts: DigestCounts::default(),
            freshness: DigestFreshness::default(),
        }
    }

    #[test]
    fn text_shows_items_counts_and_freshness() {
        let mut x = sample(Language::En);
        x.groups[0].items.push(DigestItem {
            text: "update the spec".into(),
            due: Some("2026-12-20".into()),
            source: DigestSource {
                title: "#dev".into(),
                url: Some("https://example.test/1".into()),
            },
            account_label: Some("Work".into()),
            maybe_done: Some(DigestSource {
                title: "#rel".into(),
                url: None,
            }),
        });
        x.groups[0].omitted = 2;
        x.counts.stale = 4;
        x.freshness.last_sync_at = crate::util::parse_ts("2026-12-22T23:31:00Z");
        x.freshness.sync_problem = Some(SyncProblem::Partial);
        x.freshness.entries_without_items = 7;
        let t = x.to_text();
        assert!(t.starts_with("Today's TODOs (2026-12-23)\n\nOverdue\n"));
        assert!(t.contains("- update the spec (due 2026-12-20)\n    #dev · Work · https://"));
        assert!(t.contains("? maybe done: #rel"));
        assert!(t.contains("... and 2 more"));
        assert!(t.contains("Not shown: 4 without activity"));
        // Shown in the digest's time zone.
        assert!(t.contains("Last sync 2026-12-23 08:31"));
        assert!(t.contains("had problems") && t.contains("7 entries"));
        assert!(!t.contains("Due today"), "empty groups are not shown");
        assert_eq!(x.headline(), "Today's TODOs (2026-12-23): Overdue 3");
    }

    #[test]
    fn an_empty_digest_does_not_claim_that_all_is_done() {
        let x = sample(Language::Ja);
        assert_eq!(x.title(), "今日の TODO（12/23 水）");
        assert!(x.to_text().contains("見つかりませんでした"));
        assert!(x.headline().contains("見つかりませんでした"));
    }
}
