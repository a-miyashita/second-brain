//! Digests sent to a destination (ADR-0025, digest.md "Publications").

use chrono::{DateTime, Duration, Utc};
use rusqlite::params;
use second_brain_kernel::util::ts;
use serde::Serialize;
use serde_json::Value;

use crate::catalog::{Catalog, OptionalExt, opt_ts, parse_col, req_ts};
use crate::error::{Result, StoreError};

/// A slot left `sending` this long belongs to a process that died.
const SENDING_TIMEOUT_MINUTES: i64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicationStatus {
    Sending,
    Sent,
    /// Nothing was delivered; may be tried again.
    Failed,
    /// Delivery cannot be ruled out; only `--force` sends again.
    Unknown,
}

impl PublicationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PublicationStatus::Sending => "sending",
            PublicationStatus::Sent => "sent",
            PublicationStatus::Failed => "failed",
            PublicationStatus::Unknown => "unknown",
        }
    }
}

impl std::str::FromStr for PublicationStatus {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        Ok(match s {
            "sending" => PublicationStatus::Sending,
            "sent" => PublicationStatus::Sent,
            "failed" => PublicationStatus::Failed,
            "unknown" => PublicationStatus::Unknown,
            _ => return Err(format!("unknown publication status {s:?}")),
        })
    }
}

/// A publication row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Publication {
    #[serde(skip)]
    pub id: i64,
    pub kind: String,
    pub local_date: String,
    pub sink: String,
    pub status: PublicationStatus,
    pub attempts: i64,
    #[serde(skip)]
    pub external_ref: Option<Value>,
    pub item_count: u64,
    pub error: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// The answer to a claim.
#[derive(Debug, Clone, PartialEq)]
pub enum Claim {
    /// The slot is ours: publish, then call [`Catalog::finish_publication`].
    /// `external_ref` is the reference of an earlier publication of the slot.
    Claimed(Publication),
    /// The slot is taken; nothing may be sent.
    Taken(Publication),
}

const COLS: &str = "id, kind, local_date, sink, status, attempts, external_ref, item_count, error, started_at, finished_at";

fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Publication> {
    let reference: Option<String> = r.get(6)?;
    Ok(Publication {
        id: r.get(0)?,
        kind: r.get(1)?,
        local_date: r.get(2)?,
        sink: r.get(3)?,
        status: parse_col(r.get(4)?, 4)?,
        attempts: r.get(5)?,
        external_ref: reference.and_then(|s| serde_json::from_str(&s).ok()),
        item_count: r.get(7)?,
        error: r.get(8)?,
        started_at: req_ts(r.get(9)?),
        finished_at: opt_ts(r.get(10)?),
    })
}

impl Catalog {
    /// Claim the slot of a digest before sending it. A free slot and a `failed`
    /// one can be claimed; with `force` also `sent` and `unknown`, never one that
    /// is being sent.
    pub fn claim_publication(
        &self,
        kind: &str,
        local_date: &str,
        sink: &str,
        force: bool,
    ) -> Result<Claim> {
        let now = self.now_ts();
        let dead = ts(self.now() - Duration::minutes(SENDING_TIMEOUT_MINUTES));
        self.with_tx(|tx| {
            // The first statement is a write, so the transaction holds the write
            // lock from here on: two processes cannot both claim the slot.
            tx.execute(
                "UPDATE publications SET status = 'unknown', error = 'unknown', finished_at = ?1
                 WHERE status = 'sending' AND started_at < ?2",
                params![now, dead],
            )?;
            let claimed = tx.execute(
                "INSERT INTO publications(kind, local_date, sink, status, started_at)
                 VALUES (?1, ?2, ?3, 'sending', ?4)
                 ON CONFLICT(kind, local_date, sink) DO UPDATE SET
                   status = 'sending', attempts = attempts + 1, error = NULL,
                   started_at = excluded.started_at, finished_at = NULL
                 WHERE status = 'failed' OR (?5 AND status IN ('sent', 'unknown'))",
                params![kind, local_date, sink, now, force],
            )?;
            let row = tx
                .query_row(
                    &format!(
                        "SELECT {COLS} FROM publications WHERE kind = ?1 AND local_date = ?2 AND sink = ?3"
                    ),
                    params![kind, local_date, sink],
                    from_row,
                )
                .opt()?
                .ok_or_else(|| StoreError::from(rusqlite::Error::QueryReturnedNoRows))?;
            Ok(if claimed == 1 {
                Claim::Claimed(row)
            } else {
                Claim::Taken(row)
            })
        })
    }

    /// Record the outcome of a claimed slot. `reference` replaces the stored one
    /// only when given. A slot claimed again by someone else is left alone.
    pub fn finish_publication(
        &self,
        claimed: &Publication,
        status: PublicationStatus,
        reference: Option<&Value>,
        item_count: usize,
        error: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE publications SET status = ?3, external_ref = IFNULL(?4, external_ref),
               item_count = ?5, error = ?6, finished_at = ?7
             WHERE id = ?1 AND attempts = ?2",
            params![
                claimed.id,
                claimed.attempts,
                status.as_str(),
                reference.map(Value::to_string),
                item_count as i64,
                error,
                self.now_ts()
            ],
        )?;
        Ok(())
    }

    /// Publications, newest first.
    pub fn publications(&self, sink: Option<&str>, limit: u32) -> Result<Vec<Publication>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLS} FROM publications WHERE (?1 IS NULL OR sink = ?1)
             ORDER BY local_date DESC, started_at DESC LIMIT ?2"
        ))?;
        Ok(stmt
            .query_map(params![sink, limit], from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_util::temp_catalog;
    use second_brain_kernel::clock::FixedClock;
    use serde_json::json;
    use std::sync::Arc;

    fn claim(cat: &Catalog, force: bool) -> Claim {
        cat.claim_publication("today", "2026-12-23", "slack_dm", force)
            .unwrap()
    }

    fn claimed(c: Claim) -> Publication {
        match c {
            Claim::Claimed(p) => p,
            Claim::Taken(p) => panic!("taken: {p:?}"),
        }
    }

    #[test]
    fn a_sent_slot_is_taken_until_forced() {
        let (_d, cat) = temp_catalog();
        let p = claimed(claim(&cat, false));
        assert_eq!(p.external_ref, None);
        // Being sent: not even --force takes it.
        assert!(matches!(claim(&cat, true), Claim::Taken(_)));
        cat.finish_publication(
            &p,
            PublicationStatus::Sent,
            Some(&json!({"ts": "1.0"})),
            3,
            None,
        )
        .unwrap();
        assert!(
            matches!(claim(&cat, false), Claim::Taken(p) if p.status == PublicationStatus::Sent)
        );
        // Another day and another sink have their own slots.
        claimed(
            cat.claim_publication("today", "2026-12-24", "slack_dm", false)
                .unwrap(),
        );
        claimed(
            cat.claim_publication("today", "2026-12-23", "other", false)
                .unwrap(),
        );
        let again = claimed(claim(&cat, true));
        assert_eq!(again.attempts, 2);
        assert_eq!(again.external_ref, Some(json!({"ts": "1.0"})));
        assert_eq!(cat.publications(Some("slack_dm"), 10).unwrap().len(), 2);
    }

    #[test]
    fn failed_is_retried_and_unknown_is_not() {
        let (_d, cat) = temp_catalog();
        let p = claimed(claim(&cat, false));
        cat.finish_publication(&p, PublicationStatus::Failed, None, 0, Some("auth"))
            .unwrap();
        let p = claimed(claim(&cat, false));
        cat.finish_publication(&p, PublicationStatus::Unknown, None, 0, Some("unknown"))
            .unwrap();
        assert!(matches!(claim(&cat, false), Claim::Taken(_)));
        claimed(claim(&cat, true));
    }

    #[test]
    fn a_dead_sender_leaves_an_unknown_slot() {
        let (_d, mut cat) = temp_catalog();
        let clock = Arc::new(FixedClock::new(Utc::now()));
        cat.set_clock(clock.clone());
        let old = claimed(claim(&cat, false));
        clock.advance(Duration::minutes(9));
        assert!(
            matches!(claim(&cat, false), Claim::Taken(p) if p.status == PublicationStatus::Sending)
        );
        clock.advance(Duration::minutes(2));
        assert!(
            matches!(claim(&cat, false), Claim::Taken(p) if p.status == PublicationStatus::Unknown)
        );
        // A late answer of the old sender does not touch the new claim.
        claimed(claim(&cat, true));
        cat.finish_publication(&old, PublicationStatus::Failed, None, 0, None)
            .unwrap();
        assert_eq!(
            cat.publications(None, 1).unwrap()[0].status,
            PublicationStatus::Sending
        );
    }

    #[test]
    fn only_one_of_many_connections_claims_the_slot() {
        let (_d, cat) = temp_catalog();
        let home = cat.home().clone();
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let home = home.clone();
                std::thread::spawn(move || {
                    let c = Catalog::open(&home).unwrap();
                    matches!(claim(&c, false), Claim::Claimed(_))
                })
            })
            .collect();
        let wins = threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .filter(|w| *w)
            .count();
        assert_eq!(wins, 1);
    }
}
