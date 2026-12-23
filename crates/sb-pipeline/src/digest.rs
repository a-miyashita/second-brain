//! Building a digest from the catalog and handing it to a publisher
//! (ADR-0025, digest.md). Building is deterministic and calls no LLM.

use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};
use second_brain_kernel::digest::{
    Digest, DigestCounts, DigestFreshness, DigestGroup, DigestGroupKind, DigestItem, DigestKind,
    DigestSource, Placement, PublishError, PublishRef, Publisher, SyncProblem, place,
};
use second_brain_kernel::{
    AccountStatus, EffectiveStatus, ItemKind, Language, RunStatus, Severity,
};
use second_brain_store::{Catalog, Claim, Entry, Publication, PublicationStatus, RecentFilter};
use serde_json::Value;

use crate::error::PipelineError;
use crate::items::{
    ItemSettings, ItemView, ItemsQuery, Who, attach_candidates, load_aliases, query_items,
};

/// Issue codes of failed deliveries.
pub const ISSUE_FAILED: &str = "digest.publish_failed";
pub const ISSUE_UNKNOWN: &str = "digest.delivery_unknown";

/// Days of the coverage figure in the footer.
const COVERAGE_DAYS: i64 = 7;

/// The `digest.*` settings of the builder.
#[derive(Debug, Clone)]
pub struct DigestSettings {
    pub timezone: chrono_tz::Tz,
    pub upcoming_days: u32,
    pub group_limit: usize,
    pub undated_limit: usize,
}

impl DigestSettings {
    pub fn load(cat: &Catalog) -> Result<Self, PipelineError> {
        let tz: String = cat.setting_or("digest.timezone", "UTC".into())?;
        Ok(DigestSettings {
            timezone: tz.parse().map_err(|_| {
                PipelineError::Invalid(format!("digest.timezone {tz:?} is not a time zone name"))
            })?,
            upcoming_days: cat.setting_or("digest.upcoming_days", 3)?,
            group_limit: cat.setting_or("digest.group_limit", 10usize)?.max(1),
            undated_limit: cat.setting_or("digest.undated_limit", 5)?,
        })
    }
}

/// A digest with the items it was made of (for `--json`).
#[derive(Debug, Clone)]
pub struct BuiltDigest {
    pub digest: Digest,
    /// Parallel to `digest.groups`.
    pub views: Vec<Vec<ItemView>>,
}

/// The accounts whose items a digest may hold: every account that is not disabled.
pub fn all_accounts(cat: &Catalog) -> Result<Vec<String>, PipelineError> {
    Ok(cat
        .accounts()?
        .into_iter()
        .filter(|a| a.status != AccountStatus::Disabled)
        .map(|a| a.id.to_string())
        .collect())
}

/// The accounts allowed for a sink (`digest.<sink>.source_accounts`). There is no
/// default: an unset or empty list is an error, never "all".
pub fn sink_accounts(cat: &Catalog, sink: &str) -> Result<Vec<String>, PipelineError> {
    let key = format!("digest.{sink}.source_accounts");
    let want: Vec<String> = cat.setting_or(&key, Vec::new())?;
    if want.is_empty() {
        return Err(PipelineError::Invalid(format!(
            "{key} is not set; it names the accounts whose TODOs may be sent there"
        )));
    }
    let all = all_accounts(cat)?;
    if want.iter().any(|w| w == "*") {
        return Ok(all);
    }
    let known = cat.accounts()?;
    if let Some(bad) = want
        .iter()
        .find(|w| !known.iter().any(|a| a.id.as_str() == w.as_str()))
    {
        return Err(PipelineError::Invalid(format!(
            "{key} names an unknown account: {bad}"
        )));
    }
    let out: Vec<String> = all.into_iter().filter(|a| want.contains(a)).collect();
    if out.is_empty() {
        return Err(PipelineError::Invalid(format!(
            "{key} names only disabled accounts"
        )));
    }
    Ok(out)
}

fn source_of(e: &Entry) -> DigestSource {
    DigestSource {
        title: e.title.clone(),
        url: e.cite_url().filter(|u| u.starts_with("https://")),
    }
}

fn last_sync(cat: &Catalog) -> Result<Option<DateTime<Utc>>, PipelineError> {
    Ok(cat
        .runs(Some("sync"), None, 200)?
        .into_iter()
        .find(|r| matches!(r.status, RunStatus::Ok | RunStatus::StoppedByLimit))
        .and_then(|r| r.finished_at))
}

/// Build the digest of the local day that contains `now`, from the items of
/// `accounts` only.
pub fn build_today(
    cat: &Catalog,
    accounts: &[String],
    language: Language,
    sync_problem: Option<SyncProblem>,
    now: DateTime<Utc>,
) -> Result<BuiltDigest, PipelineError> {
    // An empty filter means "every account" to the queries below.
    if accounts.is_empty() {
        return Err(PipelineError::Invalid(
            "there is no enabled account to read TODOs from".into(),
        ));
    }
    let cfg = DigestSettings::load(cat)?;
    let today = now.with_timezone(&cfg.timezone).date_naive();
    let item_settings = ItemSettings::load(cat)?;
    let answer = query_items(
        cat,
        &ItemsQuery {
            kinds: vec![ItemKind::Action],
            statuses: vec![EffectiveStatus::Open],
            who: Who::Mine,
            accounts: accounts.to_vec(),
            limit: usize::MAX,
            ..Default::default()
        },
        &load_aliases(cat)?,
        &item_settings,
        now,
    )?;

    let mut counts = DigestCounts {
        hidden_low_confidence: answer.hidden_low_confidence,
        ..Default::default()
    };
    // The query sorts actions by due date, then newest first: the order of a group.
    let mut placed: HashMap<DigestGroupKind, Vec<ItemView>> = HashMap::new();
    for v in answer.items {
        match place(
            v.row.stored.item.due.as_deref(),
            v.stale,
            today,
            cfg.upcoming_days,
        ) {
            Placement::Shown(g) => placed.entry(g).or_default().push(v),
            Placement::Stale => counts.stale += 1,
            Placement::Later => counts.later += 1,
        }
    }

    let labels: HashMap<String, String> = cat
        .accounts()?
        .into_iter()
        .map(|a| (a.id.to_string(), a.label))
        .collect();
    let mut groups = Vec::new();
    let mut views = Vec::new();
    for kind in DigestGroupKind::ALL {
        let mut group = placed.remove(&kind).unwrap_or_default();
        let limit = if kind == DigestGroupKind::Undated {
            cfg.undated_limit
        } else {
            cfg.group_limit
        };
        let omitted = group.len().saturating_sub(limit);
        group.truncate(limit);
        attach_candidates(cat, &mut group, &item_settings, now)?;
        for v in &mut group {
            // Candidates come from the whole catalog; one of another account must
            // not leak into this digest.
            v.candidates
                .retain(|c| accounts.contains(&c.row.entry.account_id));
        }
        groups.push(DigestGroup {
            group: kind,
            items: group
                .iter()
                .map(|v| DigestItem {
                    text: v.row.stored.item.text.clone(),
                    due: v.row.stored.item.due.clone(),
                    source: source_of(&v.row.entry),
                    account_label: (accounts.len() > 1).then(|| {
                        let id = &v.row.entry.account_id;
                        labels.get(id).cloned().unwrap_or_else(|| id.clone())
                    }),
                    maybe_done: v.candidates.first().map(|c| source_of(&c.row.entry)),
                })
                .collect(),
            omitted,
        });
        views.push(group);
    }

    let coverage = cat.items_coverage(&RecentFilter {
        accounts: accounts.to_vec(),
        since: Some(now - Duration::days(COVERAGE_DAYS)),
        ..Default::default()
    })?;
    Ok(BuiltDigest {
        digest: Digest {
            kind: DigestKind::Today,
            date: today,
            timezone: cfg.timezone,
            language,
            groups,
            counts,
            freshness: DigestFreshness {
                last_sync_at: last_sync(cat)?,
                sync_problem,
                entries_without_items: coverage.entries_without_items,
            },
        },
        views,
    })
}

/// The outcome of one sink.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    pub sink: String,
    pub status: PublicationStatus,
    /// Nothing was sent now, because the slot was taken.
    pub already: bool,
    pub error: Option<PublishError>,
}

impl Delivery {
    pub fn delivered(&self) -> bool {
        self.status == PublicationStatus::Sent
    }
}

/// Publish a digest once per kind, day and sink. `account` is the account the
/// issues of the sink belong to.
pub async fn publish(
    cat: &Catalog,
    publisher: &dyn Publisher,
    digest: &Digest,
    account: Option<&str>,
    force: bool,
) -> Result<Delivery, PipelineError> {
    let sink = publisher.name();
    let date = digest.date.format("%Y-%m-%d").to_string();
    let row = match cat.claim_publication(digest.kind.as_str(), &date, sink, force)? {
        Claim::Claimed(p) => p,
        Claim::Taken(p) => {
            if p.status == PublicationStatus::Unknown {
                report_unknown(cat, &p, account)?;
            }
            return Ok(Delivery {
                sink: sink.into(),
                status: p.status,
                already: true,
                error: None,
            });
        }
    };
    let previous = row.external_ref.clone().map(PublishRef);
    let result = publisher.publish(digest, previous.as_ref()).await;
    let (status, reference, error): (_, Option<Value>, _) = match result {
        Ok(r) => (PublicationStatus::Sent, Some(r.0), None),
        Err(e @ PublishError::Unknown(_)) => (PublicationStatus::Unknown, None, Some(e)),
        Err(e) => (PublicationStatus::Failed, None, Some(e)),
    };
    cat.finish_publication(
        &row,
        status,
        reference.as_ref(),
        digest.shown(),
        error.as_ref().map(PublishError::code),
    )?;
    tracing::info!(
        sink,
        status = status.as_str(),
        items = digest.shown(),
        "digest"
    );
    match (&status, &error) {
        (PublicationStatus::Unknown, _) => report_unknown(cat, &row, account)?,
        (PublicationStatus::Failed, Some(e)) => {
            cat.open_issue(
                ISSUE_FAILED,
                Severity::Error,
                account,
                None,
                &format!("the digest was not sent to {sink}: {e}"),
            )?;
        }
        _ => {}
    }
    Ok(Delivery {
        sink: sink.into(),
        status,
        already: false,
        error,
    })
}

fn report_unknown(
    cat: &Catalog,
    p: &Publication,
    account: Option<&str>,
) -> Result<(), PipelineError> {
    cat.open_issue(
        ISSUE_UNKNOWN,
        Severity::Warning,
        account,
        None,
        &format!(
            "it is unknown whether the digest of {} reached {}; look there before you send it again with --force",
            p.local_date, p.sink
        ),
    )?;
    Ok(())
}

/// Close the delivery issues, after a run in which every sink delivered.
pub fn resolve_delivery_issues(cat: &Catalog) -> Result<(), PipelineError> {
    cat.resolve_issues(ISSUE_FAILED, None)?;
    cat.resolve_issues(ISSUE_UNKNOWN, None)?;
    Ok(())
}
