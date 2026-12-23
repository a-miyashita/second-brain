//! `sb digest` (ADR-0025, digest.md).

use std::time::{Duration, Instant};

use second_brain_kernel::digest::{PublishError, Publisher, SyncProblem};
use second_brain_kernel::{AccountKind, AccountStatus, RunStatus, Secret, Severity};
use second_brain_pipeline::digest::{
    BuiltDigest, Delivery, ISSUE_FAILED, all_accounts, build_today, publish,
    resolve_delivery_issues, sink_accounts,
};
use second_brain_pipeline::sync::SyncOptions;
use second_brain_pipeline::{Limits, PipelineError};
use second_brain_slack::digest::{
    BotConnection, BotError, SINK as SLACK_DM, SlackDmPublisher, check_bot, connect_bot,
};
use second_brain_store::{Account, Catalog, PublicationStatus, SecretScope};
use serde_json::{Value, json};

use crate::Ctx;
use crate::cli::{DigestCmd, DigestSetup, DigestTodayArgs};
use crate::commands::items::item_json;
use crate::commands::retrieval::labels;
use crate::factory::SLACK_BOT_TOKEN;
use crate::util::{self, CliError, exit, failure, parse_duration, usage};

/// Account config keys written by the setup of `slack_dm`.
pub(crate) const DM_CHANNEL: &str = "digest_dm_channel";
/// The identity the DM was opened for. A DM of another person is never used.
pub(crate) const DM_IDENTITY: &str = "digest_dm_identity";

/// Wait between attempts to get the sync lock.
const LOCK_POLL: Duration = Duration::from_secs(5);

fn config_error(code: &'static str, msg: impl Into<String>) -> anyhow::Error {
    CliError {
        code,
        exit: exit::USAGE,
        message: msg.into(),
    }
    .into()
}

pub async fn run(ctx: &Ctx, c: DigestCmd) -> anyhow::Result<i32> {
    match c {
        DigestCmd::Today(a) => today(ctx, a).await,
        DigestCmd::Setup(DigestSetup::SlackDm { account, from }) => {
            setup_slack(ctx, &account, &from).await
        }
        DigestCmd::Status => status(ctx),
    }
}

/// The names in `digest.sinks`.
pub(crate) fn enabled_sinks(cat: &Catalog) -> anyhow::Result<Vec<String>> {
    Ok(cat.setting_or("digest.sinks", Vec::new())?)
}

fn check_sink_name(name: &str) -> anyhow::Result<()> {
    if name == SLACK_DM {
        Ok(())
    } else {
        Err(config_error(
            "digest.unknown_sink",
            format!("unknown sink {name:?} (available: {SLACK_DM})"),
        ))
    }
}

fn source_accounts(cat: &Catalog, sink: &str) -> anyhow::Result<Vec<String>> {
    sink_accounts(cat, sink)
        .map_err(|e| config_error("digest.source_accounts_unset", e.to_string()))
}

/// A sink that is ready to publish.
struct Sink {
    account: String,
    accounts: Vec<String>,
    publisher: Box<dyn Publisher>,
}

/// The account, bot token and DM of the `slack_dm` sink.
fn slack_dm_config(cat: &Catalog) -> anyhow::Result<(Account, Secret, String)> {
    let again = "run `sb digest setup slack-dm`";
    let bad = |m: String| config_error("digest.config", format!("{m}; {again}"));
    let id: String = cat.setting_or("digest.slack_dm.account", String::new())?;
    if id.is_empty() {
        return Err(bad("digest.slack_dm.account is not set".into()));
    }
    let a = cat
        .account_by_str(&id)?
        .filter(|a| a.kind == AccountKind::Slack)
        .ok_or_else(|| bad(format!("{id} is not a Slack account")))?;
    if a.status == AccountStatus::Disabled {
        return Err(config_error(
            "digest.config",
            format!("account {id} is disabled"),
        ));
    }
    let token = cat
        .secret(&SecretScope::Account(a.id.clone()), SLACK_BOT_TOKEN)?
        .ok_or_else(|| bad(format!("no bot token is stored for {id}")))?;
    let text = |k: &str| a.config.get(k).and_then(Value::as_str);
    let channel = text(DM_CHANNEL)
        .filter(|c| !c.is_empty())
        .ok_or_else(|| bad(format!("the DM of {id} is not known")))?
        .to_string();
    if text(DM_IDENTITY) != a.identity.as_deref() {
        return Err(bad(format!(
            "{id} signed in as another user since the setup"
        )));
    }
    Ok((a, token, channel))
}

fn sink(cat: &Catalog, name: &str) -> anyhow::Result<Sink> {
    check_sink_name(name)?;
    let (account, token, channel) = slack_dm_config(cat)?;
    Ok(Sink {
        account: account.id.to_string(),
        accounts: source_accounts(cat, name)?,
        publisher: Box::new(
            SlackDmPublisher::new(token, channel, None)
                .map_err(|e| failure("digest.config", e.to_string()))?,
        ),
    })
}

/// Problems of the configured sinks, for `sb doctor`.
pub(crate) fn sink_problems(cat: &Catalog) -> anyhow::Result<Vec<String>> {
    Ok(enabled_sinks(cat)?
        .iter()
        .filter_map(|n| sink(cat, n).err().map(|e| format!("{n}: {e}")))
        .collect())
}

/// `auth.test` with the bot token of the `slack_dm` sink. Sends nothing.
pub(crate) async fn sink_online(cat: &Catalog) -> anyhow::Result<Result<(), String>> {
    let (a, token, _) = match slack_dm_config(cat) {
        Ok(x) => x,
        Err(e) => return Ok(Err(e.to_string())),
    };
    Ok(check_bot(&token, a.identity.as_deref(), None)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string()))
}

fn build(
    ctx: &Ctx,
    cat: &Catalog,
    accounts: &[String],
    problem: Option<SyncProblem>,
) -> anyhow::Result<BuiltDigest> {
    build_today(cat, accounts, ctx.language(cat), problem, cat.now()).map_err(|e| match e {
        PipelineError::AliasesEmpty => config_error("aliases.empty", e.to_string()),
        PipelineError::Invalid(m) => config_error("digest.config", m),
        e => e.into(),
    })
}

/// Outcome of the sync before the digest.
enum Synced {
    Done(Option<SyncProblem>),
    Interrupted,
}

/// A normal sync with a time limit. Its problems are reported, never fatal: the
/// digest is built from what the catalog has.
async fn sync_first(ctx: &Ctx, limit: Duration) -> anyhow::Result<Synced> {
    let deadline = Instant::now() + limit;
    loop {
        let opts = SyncOptions {
            limits: Limits {
                deadline: Some(deadline),
                ..Default::default()
            },
            ..Default::default()
        };
        let r = ctx.pipeline()?.sync(&opts).await;
        if ctx.cancel.is_cancelled() {
            return Ok(Synced::Interrupted);
        }
        let problem = match r {
            Ok(r) => {
                for e in r.stats.errors.iter().take(10) {
                    eprintln!("warning: sync: {e}");
                }
                match r.status {
                    Some(RunStatus::Interrupted) => return Ok(Synced::Interrupted),
                    Some(RunStatus::Partial) => Some(SyncProblem::Partial),
                    Some(RunStatus::Failed) => Some(SyncProblem::Failed),
                    Some(RunStatus::StoppedByLimit) => Some(SyncProblem::StoppedByLimit),
                    _ => None,
                }
            }
            Err(PipelineError::Locked) if Instant::now() < deadline => {
                tokio::select! {
                    _ = tokio::time::sleep(LOCK_POLL) => {}
                    _ = ctx.cancel.cancelled() => return Ok(Synced::Interrupted),
                }
                continue;
            }
            Err(PipelineError::Locked) => Some(SyncProblem::Locked),
            Err(e) => {
                eprintln!("warning: sync: {e}");
                tracing::warn!("the sync before the digest failed: {e}");
                Some(SyncProblem::Failed)
            }
        };
        return Ok(Synced::Done(problem));
    }
}

async fn today(ctx: &Ctx, a: DigestTodayArgs) -> anyhow::Result<i32> {
    let cat = ctx.catalog()?;
    let limit: String = cat.setting_or("digest.sync_time_limit", "10m".into())?;
    let limit = parse_duration(&limit)?;
    let mut names = a.to.clone();
    names.dedup();
    for n in &names {
        check_sink_name(n)?;
    }
    if !a.publish {
        let problem = match a.sync {
            true => match sync_first(ctx, limit).await? {
                Synced::Done(p) => p,
                Synced::Interrupted => return Ok(exit::INTERRUPTED),
            },
            false => None,
        };
        return preview(ctx, &cat, &names, problem);
    }

    let enabled = enabled_sinks(&cat)?;
    if names.is_empty() {
        names = enabled.clone();
    }
    if names.is_empty() {
        return Err(config_error(
            "digest.no_sink",
            "no destination is turned on (digest.sinks); run `sb digest setup slack-dm`",
        ));
    }
    if let Some(n) = names.iter().find(|n| !enabled.contains(n)) {
        return Err(config_error(
            "digest.no_sink",
            format!("{n} is not turned on (digest.sinks); run `sb digest setup slack-dm`"),
        ));
    }
    let run_id = cat.start_run("digest", ctx.trigger)?;
    let r = publish_to(ctx, &cat, &a, &names, limit).await;
    let (status, error) = match &r {
        Ok(Published { code, .. }) => (
            match *code {
                exit::OK => RunStatus::Ok,
                exit::PROBLEMS => RunStatus::Partial,
                exit::INTERRUPTED => RunStatus::Interrupted,
                _ => RunStatus::Failed,
            },
            None,
        ),
        Err(e) => {
            // A scheduled run has no reader: leave the reason in `sb doctor`.
            let m = format!("{e:#}");
            cat.open_issue(
                ISSUE_FAILED,
                Severity::Error,
                None,
                None,
                &format!("the digest was not sent: {m}"),
            )?;
            (RunStatus::Failed, Some(m))
        }
    };
    let deliveries: Vec<Value> = r
        .as_ref()
        .map(|p| p.deliveries.iter().map(delivery_json).collect())
        .unwrap_or_default();
    cat.finish_run(
        run_id,
        status,
        &json!({"publications": deliveries}),
        error.as_deref(),
    )?;
    let p = r?;
    if let Some(shown) = &p.shown {
        if ctx.json {
            let mut v = digest_json(&cat, shown)?;
            v["publications"] = json!(deliveries);
            ctx.out_json("sb.digest/v1", v);
        } else {
            for d in &p.deliveries {
                eprintln!("{}", delivery_text(d));
            }
        }
    }
    Ok(p.code)
}

struct Published {
    code: i32,
    deliveries: Vec<Delivery>,
    /// The digest for `--json`; `None` when the run was interrupted.
    shown: Option<BuiltDigest>,
}

async fn publish_to(
    ctx: &Ctx,
    cat: &Catalog,
    a: &DigestTodayArgs,
    names: &[String],
    limit: Duration,
) -> anyhow::Result<Published> {
    // Before the sync: a configuration error should not cost a sync.
    for n in names {
        sink(cat, n)?;
    }
    let interrupted = |deliveries| Published {
        code: exit::INTERRUPTED,
        deliveries,
        shown: None,
    };
    let problem = if a.sync {
        match sync_first(ctx, limit).await? {
            Synced::Done(p) => p,
            Synced::Interrupted => return Ok(interrupted(vec![])),
        }
    } else {
        None
    };
    let mut deliveries = Vec::new();
    let mut only = None;
    for n in names {
        if ctx.cancel.is_cancelled() {
            return Ok(interrupted(deliveries));
        }
        // Read again: the sync may have changed the account's state.
        let s = sink(cat, n)?;
        let built = build(ctx, cat, &s.accounts, problem)?;
        deliveries.push(
            publish(
                cat,
                s.publisher.as_ref(),
                &built.digest,
                Some(&s.account),
                a.force,
            )
            .await?,
        );
        only = Some(built);
    }
    let shown = match only {
        Some(b) if names.len() == 1 => b,
        _ => build(ctx, cat, &all_accounts(cat)?, problem)?,
    };
    let sent = deliveries.iter().filter(|d| d.delivered()).count();
    if sent == deliveries.len() {
        resolve_delivery_issues(cat)?;
    }
    Ok(Published {
        code: match sent {
            // Delivered, but from data that is not up to date.
            n if n == deliveries.len() && problem.is_some() => exit::PROBLEMS,
            n if n == deliveries.len() => exit::OK,
            0 => exit::FAILURE,
            _ => exit::PROBLEMS,
        },
        deliveries,
        shown: Some(shown),
    })
}

fn preview(
    ctx: &Ctx,
    cat: &Catalog,
    names: &[String],
    problem: Option<SyncProblem>,
) -> anyhow::Result<i32> {
    if names.is_empty() {
        let b = build(ctx, cat, &all_accounts(cat)?, problem)?;
        if ctx.json {
            ctx.out_json("sb.digest/v1", digest_json(cat, &b)?);
        } else {
            println!("{}", b.digest.to_text());
        }
        return Ok(exit::OK);
    }
    // One sink exists today; the names were checked.
    let b = build(ctx, cat, &source_accounts(cat, SLACK_DM)?, problem)?;
    let r = second_brain_slack::digest::render(&b.digest);
    if ctx.json {
        let mut v = digest_json(cat, &b)?;
        v["previews"] = json!([{"sink": SLACK_DM, "text": r.text, "payload": r.payload}]);
        ctx.out_json("sb.digest/v1", v);
    } else {
        println!("{}", r.text);
    }
    Ok(exit::OK)
}

fn digest_json(cat: &Catalog, b: &BuiltDigest) -> anyhow::Result<Value> {
    let labels = labels(cat)?;
    let d = &b.digest;
    let groups = d
        .groups
        .iter()
        .zip(&b.views)
        .map(|(g, views)| {
            Ok(json!({
                "group": g.group,
                "items": views
                    .iter()
                    .map(|v| item_json(cat, &labels, v))
                    .collect::<anyhow::Result<Vec<_>>>()?,
                "omitted": g.omitted,
            }))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(json!({
        "kind": d.kind,
        "date": d.date.format("%Y-%m-%d").to_string(),
        "timezone": d.timezone.name(),
        "groups": groups,
        "counts": d.counts,
        "freshness": d.freshness,
        "publications": [],
    }))
}

fn delivery_json(d: &Delivery) -> Value {
    json!({
        "sink": d.sink,
        "status": d.status,
        "already_sent": d.already && d.delivered(),
        "error": d.error.as_ref().map(|e| json!({"code": e.code(), "message": e.to_string()})),
    })
}

fn delivery_text(d: &Delivery) -> String {
    let sink = &d.sink;
    match (d.status, d.already) {
        (PublicationStatus::Sent, false) => format!("Sent the digest to {sink}."),
        (PublicationStatus::Sent, true) => {
            format!("Today's digest was already sent to {sink} (--force sends it again).")
        }
        (PublicationStatus::Sending, _) => {
            format!("Another process is sending the digest to {sink}.")
        }
        (PublicationStatus::Unknown, _) => format!(
            "It is unknown whether today's digest reached {sink}{}. Look there first; --force sends it again.",
            detail(&d.error)
        ),
        (PublicationStatus::Failed, _) => format!(
            "The digest was not sent to {sink}{}. The next run tries again.",
            detail(&d.error)
        ),
    }
}

fn detail(e: &Option<PublishError>) -> String {
    e.as_ref().map(|e| format!(" ({e})")).unwrap_or_default()
}

fn status(ctx: &Ctx) -> anyhow::Result<i32> {
    let cat = ctx.catalog()?;
    let rows = cat.publications(None, 14)?;
    let sinks = enabled_sinks(&cat)?;
    if ctx.json {
        ctx.out_json(
            "sb.digest-status/v1",
            json!({"sinks": sinks, "publications": rows}),
        );
        return Ok(exit::OK);
    }
    if sinks.is_empty() {
        println!("No destination is turned on. Run `sb digest setup slack-dm`.");
    } else {
        println!("Destinations: {}", sinks.join(", "));
    }
    for r in rows {
        println!(
            "{}  {:<10} {:<8} {} items{}",
            r.local_date,
            r.sink,
            r.status.as_str(),
            r.item_count,
            r.error.map(|e| format!("  ({e})")).unwrap_or_default()
        );
    }
    Ok(exit::OK)
}

/// Check `--from`: known accounts, or `all`.
fn parse_from(cat: &Catalog, from: &[String]) -> anyhow::Result<Vec<String>> {
    let from: Vec<String> = from
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if from.iter().any(|f| f == "all" || f == "*") {
        return Ok(vec!["*".into()]);
    }
    if from.is_empty() {
        return Err(usage("--from names the accounts whose TODOs may be sent"));
    }
    let known = cat.accounts()?;
    for f in &from {
        if !known.iter().any(|a| a.id.as_str() == f) {
            return Err(failure("account.not_found", format!("no account {f}")));
        }
    }
    Ok(from)
}

async fn setup_slack(ctx: &Ctx, id: &str, from: &[String]) -> anyhow::Result<i32> {
    let cat = ctx.catalog()?;
    let a = cat
        .account_by_str(id)?
        .ok_or_else(|| failure("account.not_found", format!("no account {id}")))?;
    if a.kind != AccountKind::Slack {
        return Err(usage(format!("{id} is not a Slack account")));
    }
    let from = parse_from(&cat, from)?;
    let token =
        Secret::new(util::read_secret("Bot User OAuth Token of the Slack app (xoxb-...)")?.trim());
    let c = connect_bot(&token, a.identity.as_deref(), None)
        .await
        .map_err(|e| {
            let code = match e {
                BotError::NotABotToken => "digest.not_a_bot_token",
                BotError::NoIdentity => "digest.config",
                BotError::WorkspaceMismatch { .. } => "digest.workspace_mismatch",
                BotError::MissingScopes(_) => "digest.missing_scopes",
                BotError::Slack(_) => "auth.slack",
            };
            failure(code, e.to_string())
        })?;
    store_slack(&cat, &a, &token, &c, &from)?;
    let (names, all) = (from.join(", "), from == ["*"]);
    if ctx.json {
        ctx.out_json(
            "sb.digest-setup/v1",
            json!({"sink": SLACK_DM, "account": id, "workspace": c.team, "bot": c.bot_name,
                   "source_accounts": from}),
        );
    } else {
        eprintln!(
            "TODOs of {} will be sent to your DM with {} in the Slack workspace {}.",
            if all {
                "ALL accounts, also ones added later,".to_string()
            } else {
                names
            },
            c.bot_name,
            c.team
        );
        eprintln!("Nothing was sent yet. See what would be: `sb digest today --to {SLACK_DM}`");
        eprintln!("Send it now: `sb digest today --publish`");
        eprintln!("Send it every morning: `sb setup schedule --digest-time 08:30`");
    }
    Ok(exit::OK)
}

/// Store a checked bot connection and turn the sink on.
fn store_slack(
    cat: &Catalog,
    a: &Account,
    token: &Secret,
    c: &BotConnection,
    from: &[String],
) -> anyhow::Result<()> {
    // The channel first: from here on, sync does not read the DM.
    let mut config = a.config.clone();
    config[DM_CHANNEL] = json!(c.channel);
    config[DM_IDENTITY] = json!(a.identity);
    cat.update_account(&a.id, None, None, Some(&config))?;
    cat.set_secret(&SecretScope::Account(a.id.clone()), SLACK_BOT_TOKEN, token)?;
    cat.set_setting("digest.slack_dm.account", &json!(a.id))?;
    cat.set_setting("digest.slack_dm.source_accounts", &json!(from))?;
    let mut sinks = enabled_sinks(cat)?;
    if !sinks.iter().any(|s| s == SLACK_DM) {
        sinks.push(SLACK_DM.into());
        cat.set_setting("digest.sinks", &json!(sinks))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use second_brain_kernel::AccountId;
    use second_brain_store::Home;

    fn open() -> (tempfile::TempDir, Catalog, Account) {
        let d = tempfile::tempdir().unwrap();
        let cat = Catalog::create(&Home::new(d.path().join("h"))).unwrap();
        let id = AccountId::new("acme").unwrap();
        cat.add_account(
            &id,
            AccountKind::Slack,
            "Acme",
            Some("T1:U1"),
            &json!({"full_channels": ["dev"]}),
        )
        .unwrap();
        let a = cat.account(&id).unwrap().unwrap();
        (d, cat, a)
    }

    #[test]
    fn setup_turns_the_sink_on_and_an_identity_change_turns_it_off() {
        let (_d, cat, a) = open();
        assert!(sink(&cat, SLACK_DM).is_err());
        assert!(sink_problems(&cat).unwrap().is_empty(), "not enabled");
        let c = BotConnection {
            team: "Acme".into(),
            bot_name: "sb".into(),
            channel: "D9".into(),
        };
        let token = Secret::new("xoxb-1");
        store_slack(&cat, &a, &token, &c, &["acme".into()]).unwrap();
        store_slack(&cat, &a, &token, &c, &["acme".into()]).unwrap();
        assert_eq!(enabled_sinks(&cat).unwrap(), [SLACK_DM]);
        let s = sink(&cat, SLACK_DM).unwrap();
        assert_eq!(s.accounts, ["acme"]);
        let a = cat.account(&a.id).unwrap().unwrap();
        assert_eq!(a.config["full_channels"], json!(["dev"]), "keys are kept");

        // The DM belongs to the old user: never write there again.
        cat.update_account(&a.id, None, Some("T1:U2"), None)
            .unwrap();
        assert!(sink(&cat, SLACK_DM).is_err());
        assert_eq!(sink_problems(&cat).unwrap().len(), 1);
    }

    #[test]
    fn source_accounts_are_checked() {
        let (_d, cat, _) = open();
        assert_eq!(parse_from(&cat, &["acme".into()]).unwrap(), ["acme"]);
        assert_eq!(parse_from(&cat, &["all".into()]).unwrap(), ["*"]);
        assert!(parse_from(&cat, &["nope".into()]).is_err());
        assert!(parse_from(&cat, &[" ".into()]).is_err());
    }
}
