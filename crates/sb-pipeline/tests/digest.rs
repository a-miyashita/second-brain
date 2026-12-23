//! Building and publishing digests (ADR-0025, digest.md). All data is synthetic.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::Mutex;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use second_brain_kernel::clock::FixedClock;
use second_brain_kernel::digest::{
    Digest, DigestGroupKind, PublishError, PublishRef, Publisher, Rendered,
};
use second_brain_kernel::util::parse_ts;
use second_brain_kernel::{
    AccountId, AccountKind, AccountStatus, Confidence, EntryOrigin, Generator, GeneratorKind,
    ItemKind, ItemStatus, Language, NewItem, SourceKind, SourceRef, Usage,
};
use second_brain_pipeline::PipelineError;
use second_brain_pipeline::digest::{self, build_today, publish, sink_accounts};
use second_brain_store::{
    Catalog, EntryUpdate, Home, NormalizedUpdate, PublicationStatus, SummaryCommit, SummaryDecision,
};
use serde_json::json;

const NOW: &str = "2026-12-22T23:00:00Z";

fn now() -> DateTime<Utc> {
    parse_ts(NOW).unwrap()
}

fn open() -> (tempfile::TempDir, Catalog) {
    let d = tempfile::tempdir().unwrap();
    let home = Home::new(d.path().join("h"));
    Catalog::create(&home).unwrap();
    let cat = Catalog::open_with_clock(&home, Arc::new(FixedClock::new(now()))).unwrap();
    // 23:00 UTC is already the 23rd in Tokyo.
    cat.set_setting("digest.timezone", &json!("Asia/Tokyo"))
        .unwrap();
    for (id, label) in [("acme", "Acme"), ("other", "Other Corp")] {
        cat.add_account(
            &AccountId::new(id).unwrap(),
            AccountKind::Slack,
            label,
            Some("T1:U1"),
            &json!({"extra_aliases": {"names": ["Dana"], "emails": []}}),
        )
        .unwrap();
    }
    (d, cat)
}

fn item(kind: ItemKind, status: ItemStatus, text: &str, due: Option<&str>, at: &str) -> NewItem {
    NewItem {
        ordinal: 0,
        kind,
        text: text.into(),
        status: Some(status),
        owner: Some("Dana".into()),
        requester: None,
        due: due.map(str::to_string),
        actors: vec!["Dana".into()],
        occurred_at: parse_ts(at),
        confidence: Confidence::High,
        evidence: None,
        scope_key: format!("slack:{text}"),
    }
}

fn todo(text: &str, due: Option<&str>) -> NewItem {
    item(
        ItemKind::Action,
        ItemStatus::Open,
        text,
        due,
        "2026-12-20T00:00:00Z",
    )
}

fn seed(cat: &Catalog, account: &str, source_id: &str, mut items: Vec<NewItem>) {
    for (n, i) in items.iter_mut().enumerate() {
        i.ordinal = n as _;
    }
    let t = parse_ts("2026-12-20T00:00:00Z");
    let url = Some(format!("https://example.test/{source_id}"));
    let id = cat
        .upsert_entry(&EntryUpdate {
            source_ref: SourceRef {
                account_id: AccountId::new(account).unwrap(),
                source_kind: SourceKind::SlackThread,
                source_id: source_id.into(),
                source_url: url.clone(),
                created_at: t,
                updated_at: t,
            },
            origin: EntryOrigin::Sync,
            raw: None,
            fetch_state: None,
            metadata: None,
            normalized: Some(NormalizedUpdate {
                title: format!("title {source_id}"),
                source_url: url,
                source_created_at: t,
                source_updated_at: t,
                sections: vec![],
                summary: SummaryDecision::Pending,
                links: vec![],
            }),
        })
        .unwrap()
        .entry_id;
    cat.commit_summary(&SummaryCommit {
        entry_id: id,
        sections: vec![],
        generator: Generator {
            kind: GeneratorKind::LlmApi,
            provider: "test".into(),
            model: "test".into(),
            prompt_version: Some("conversation-summary/v2".into()),
        },
        profile: None,
        input_hash: "b2:x".into(),
        usage: Usage::default(),
        cost_usd: Some(0.0),
        run_id: None,
        items,
        item_counts: None,
    })
    .unwrap();
}

fn accounts(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn texts(d: &Digest, kind: DigestGroupKind) -> Vec<&str> {
    d.groups
        .iter()
        .find(|g| g.group == kind)
        .unwrap()
        .items
        .iter()
        .map(|i| i.text.as_str())
        .collect()
}

#[test]
fn today_is_the_local_day_and_groups_are_limited() {
    let (_d, cat) = open();
    cat.set_setting("digest.group_limit", &json!(2)).unwrap();
    cat.set_setting("digest.undated_limit", &json!(1)).unwrap();
    let mut old = todo("forgotten", None);
    old.occurred_at = parse_ts("2026-09-01T00:00:00Z");
    let mut newer = todo("undated new", None);
    newer.occurred_at = parse_ts("2026-12-21T00:00:00Z");
    let mut done = todo("already done", Some("2026-12-23"));
    done.status = Some(ItemStatus::Done);
    let mut kei = todo("not mine", Some("2026-12-23"));
    kei.owner = Some("Kei".into());
    seed(
        &cat,
        "acme",
        "a",
        vec![
            todo("late 3", Some("2026-12-22")),
            todo("late 1", Some("2026-12-01")),
            todo("late 2", Some("2026-12-02")),
            todo("due today", Some("2026-12-23")),
            todo("soon", Some("2026-12-26")),
            todo("far", Some("2027-01-31")),
            todo("undated old", None),
            newer,
            old,
            done,
            kei,
        ],
    );
    let d = build_today(&cat, &accounts(&["acme"]), Language::En, None, now())
        .unwrap()
        .digest;
    assert_eq!(d.date.to_string(), "2026-12-23");
    assert_eq!(texts(&d, DigestGroupKind::Overdue), ["late 1", "late 2"]);
    assert_eq!(d.groups[0].omitted, 1);
    assert_eq!(texts(&d, DigestGroupKind::Today), ["due today"]);
    assert_eq!(texts(&d, DigestGroupKind::Upcoming), ["soon"]);
    assert_eq!(texts(&d, DigestGroupKind::Undated), ["undated new"]);
    assert_eq!(d.groups[3].omitted, 1);
    assert_eq!((d.counts.stale, d.counts.later), (1, 1));
    assert_eq!(
        d.groups[1].items[0].account_label, None,
        "one account needs no label"
    );
}

#[test]
fn nothing_of_another_account_reaches_the_digest() {
    let (_d, cat) = open();
    seed(
        &cat,
        "acme",
        "a",
        vec![todo("update the csv export spec", Some("2026-12-23"))],
    );
    seed(
        &cat,
        "other",
        "secret",
        vec![
            todo("other work", Some("2026-12-23")),
            // A candidate resolution of the item above, by the same person.
            item(
                ItemKind::Action,
                ItemStatus::Done,
                "update the csv export spec",
                None,
                "2026-12-21T00:00:00Z",
            ),
        ],
    );
    let only = build_today(&cat, &accounts(&["acme"]), Language::En, None, now()).unwrap();
    assert_eq!(only.digest.shown(), 1);
    let t = only.digest.to_text();
    assert!(
        !t.contains("other") && !t.contains("Other") && !t.contains("secret"),
        "{t}"
    );
    assert!(only.views[1][0].candidates.is_empty());

    // With both accounts allowed, the candidate and the labels are shown.
    let both = build_today(
        &cat,
        &accounts(&["acme", "other"]),
        Language::En,
        None,
        now(),
    )
    .unwrap()
    .digest;
    assert_eq!(both.shown(), 2);
    let spec = both.groups[1]
        .items
        .iter()
        .find(|i| i.text.contains("csv"))
        .unwrap();
    assert_eq!(spec.maybe_done.as_ref().unwrap().title, "title secret");
    assert_eq!(spec.account_label.as_deref(), Some("Acme"));
}

#[test]
fn the_accounts_of_a_sink_must_be_named() {
    let (_d, cat) = open();
    let set = |v| {
        cat.set_setting("digest.slack_dm.source_accounts", &v)
            .unwrap();
        sink_accounts(&cat, "slack_dm")
    };
    assert!(sink_accounts(&cat, "slack_dm").is_err(), "unset");
    assert!(set(json!([])).is_err(), "empty is not everything");
    assert!(set(json!(["acme", "nope"])).is_err());
    assert_eq!(set(json!(["acme"])).unwrap(), ["acme"]);
    assert_eq!(set(json!(["*"])).unwrap().len(), 2);
    cat.set_account_status(&AccountId::new("other").unwrap(), AccountStatus::Disabled)
        .unwrap();
    assert_eq!(set(json!(["*"])).unwrap(), ["acme"]);
    assert!(set(json!(["other"])).is_err());
    assert!(build_today(&cat, &[], Language::En, None, now()).is_err());
}

#[test]
fn without_aliases_the_digest_fails_instead_of_being_empty() {
    let (_d, cat) = open();
    for id in ["acme", "other"] {
        cat.update_account(&AccountId::new(id).unwrap(), None, None, Some(&json!({})))
            .unwrap();
    }
    let r = build_today(&cat, &accounts(&["acme"]), Language::En, None, now());
    assert!(matches!(r, Err(PipelineError::AliasesEmpty)));
}

/// Answers with the queued results and records the references it was given.
#[derive(Default)]
struct Fake {
    results: Mutex<Vec<Result<PublishRef, PublishError>>>,
    seen: Mutex<Vec<Option<PublishRef>>>,
}

#[async_trait]
impl Publisher for Fake {
    fn name(&self) -> &'static str {
        "fake"
    }
    fn render(&self, d: &Digest) -> Rendered {
        Rendered {
            text: d.to_text(),
            payload: None,
        }
    }
    async fn publish(
        &self,
        _: &Digest,
        previous: Option<&PublishRef>,
    ) -> Result<PublishRef, PublishError> {
        self.seen.lock().unwrap().push(previous.cloned());
        self.results.lock().unwrap().remove(0)
    }
}

#[tokio::test]
async fn a_digest_is_sent_once_and_failures_become_issues() {
    let (_d, cat) = open();
    let d = build_today(&cat, &accounts(&["acme"]), Language::En, None, now())
        .unwrap()
        .digest;
    let ok = || Ok(PublishRef(json!({"n": 1})));
    let fake = Fake {
        results: Mutex::new(vec![
            Err(PublishError::Auth("revoked".into())),
            ok(),
            Err(PublishError::Unknown("timeout".into())),
            ok(),
        ]),
        ..Default::default()
    };
    let issues = |cat: &Catalog| -> Vec<String> {
        cat.open_issues()
            .unwrap()
            .into_iter()
            .map(|i| i.code)
            .collect()
    };
    let run = async |force| publish(&cat, &fake, &d, Some("acme"), force).await.unwrap();

    let r = run(false).await;
    assert_eq!(r.status, PublicationStatus::Failed);
    assert_eq!(issues(&cat), [digest::ISSUE_FAILED]);
    // A failure is tried again by the next run.
    let r = run(false).await;
    assert!(r.delivered() && !r.already);
    digest::resolve_delivery_issues(&cat).unwrap();
    assert!(issues(&cat).is_empty());
    // Sent: a second run is quiet.
    let r = run(false).await;
    assert!(r.delivered() && r.already);
    assert_eq!(fake.seen.lock().unwrap().len(), 2);
    // Forced, with an unclear outcome: not repeated automatically.
    let r = run(true).await;
    assert_eq!(r.status, PublicationStatus::Unknown);
    assert_eq!(issues(&cat), [digest::ISSUE_UNKNOWN]);
    let r = run(false).await;
    assert!(r.already && !r.delivered());
    assert_eq!(fake.seen.lock().unwrap().len(), 3);
    assert!(run(true).await.delivered());
    // The reference of the earlier message is handed over.
    assert_eq!(
        fake.seen.lock().unwrap().last().unwrap(),
        &Some(PublishRef(json!({"n": 1})))
    );
}
