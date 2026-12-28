//! Trust and release distribution over NATS request/reply.
//!
//! The api process answers two subjects from the database, in queue group
//! `api` so any replica serves a request:
//!
//! - `svc.trust.latest`: a CBOR map `{manifest?, revocations?, techlist?}` of
//!   the newest stored envelopes ([`TrustLatest`]);
//! - `svc.release.latest`: a CBOR map `{release?}` ([`ReleaseLatest`]); an
//!   empty map when no release is stored. While a staged rollout has not
//!   reached the asking agent ([`rmm_db::rollout`]), it is the last release
//!   that went to everyone, or empty.
//!
//! The reply is untrusted data: agents verify every envelope against their
//! compiled roots, so a wrong or stale answer can only withhold an update.
//! When the database fails no reply is sent and the agent's request times out.

use std::sync::Arc;

use futures_util::StreamExt;
use rmm_db::rollout::{self, Decision};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::{releases, repo};
use rmm_proto::canonical::to_canonical_vec;
use rmm_trust::docs::{
    ArtifactRevocations, ReleaseLatest, ReleaseManifest, TrustLatest, decode_doc,
};
use rmm_trust::envelope::Envelope;
use rmm_trust::keys::Bytes;
use sqlx::PgPool;
use sqlx::types::Uuid;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use crate::ApiError;
use crate::actions::unix_now;
use crate::fleet;
use crate::state::AppState;

/// Subject answered with the latest trust documents.
pub const TRUST_SUBJECT: &str = "svc.trust.latest";
/// Subject answered with the latest release.
pub const RELEASE_SUBJECT: &str = "svc.release.latest";
/// Queue group of the responders.
pub const QUEUE_GROUP: &str = "api";
/// Requests answered concurrently per subject; extra requests are dropped and
/// the agent retries on its next refresh.
const MAX_IN_FLIGHT: usize = 32;

async fn latest(pool: &PgPool) -> Result<releases::Latest, ApiError> {
    let mut tx = begin_scoped(pool, &Scope::Service("distribution"), "api").await?;
    let latest = releases::latest(&mut tx).await?;
    tx.commit().await?;
    Ok(latest)
}

/// The `svc.trust.latest` reply.
pub async fn trust_reply(pool: &PgPool) -> Result<Vec<u8>, ApiError> {
    let l = latest(pool).await?;
    let doc = TrustLatest {
        manifest: l.manifest.map(|(_, e)| Bytes(e)),
        revocations: l.revocations.map(|(_, e)| Bytes(e)),
        techlist: l.techlist.map(|(_, e)| Bytes(e)),
    };
    to_canonical_vec(&doc).map_err(ApiError::internal)
}

/// The agent that asks. Requests carry no name, but an agent can listen only
/// under `_INBOX_<its id>`, so the answer reaches nobody else.
fn asking_agent(reply: &str) -> Option<Uuid> {
    let (prefix, _) = reply.split_once('.')?;
    Uuid::parse_str(prefix.strip_prefix("_INBOX_")?).ok()
}

/// The `svc.release.latest` reply for a request with this reply subject.
pub async fn release_reply(pool: &PgPool, reply: &str) -> Result<Vec<u8>, ApiError> {
    let mut tx = begin_scoped(pool, &Scope::Service("distribution"), "api").await?;
    let release = release_for(&mut tx, asking_agent(reply)).await?;
    tx.commit().await?;
    let doc = ReleaseLatest {
        release: release.map(Bytes),
    };
    to_canonical_vec(&doc).map_err(ApiError::internal)
}

/// The newest release if `agent` is offered it. Until then an agent on an
/// older version still gets the last release that went to everyone.
async fn release_for(
    tx: &mut repo::Tx<'_>,
    agent: Option<Uuid>,
) -> Result<Option<Vec<u8>>, ApiError> {
    let latest = releases::latest(tx).await?;
    let Some((newest, envelope)) = latest.release else {
        return Ok(None);
    };
    // Verified on upload, so one that does not decode is a fault.
    let revocations = latest
        .revocations
        .map(|(_, env)| {
            let env = Envelope::from_bytes(&env).map_err(ApiError::internal)?;
            decode_doc::<ArtifactRevocations>(&env.payload.0).map_err(ApiError::internal)
        })
        .transpose()?;
    let revocations = revocations.as_ref();

    let newest_usable = usable(&envelope, revocations)?;
    if newest_usable && offered(tx, newest, &envelope, agent).await? {
        return Ok(Some(envelope));
    }
    let Some(agent) = agent else { return Ok(None) };
    let Some(version) = rollout::agent_version(tx, agent).await? else {
        return Ok(None);
    };
    // One that was offered the newest release and is still on its old version
    // is a failure to look at. Another update would hide that.
    if newest_usable && rollout::was_offered(tx, newest, agent).await? {
        return Ok(None);
    }
    let mut before = newest;
    while let Some((seq, envelope)) = rollout::for_everyone_before(tx, before).await? {
        if !usable(&envelope, revocations)? {
            before = seq;
            continue;
        }
        let update = fleet::is_older(&version, &fleet::release_version(&envelope)?)
            && offered(tx, seq, &envelope, Some(agent)).await?;
        return Ok(update.then_some(envelope));
    }
    Ok(None)
}

/// Whether agents would accept this release: it has not expired, and neither
/// it nor one of its files is revoked.
fn usable(envelope: &[u8], revocations: Option<&ArtifactRevocations>) -> Result<bool, ApiError> {
    let env = Envelope::from_bytes(envelope).map_err(ApiError::internal)?;
    let doc: ReleaseManifest = decode_doc(&env.payload.0).map_err(ApiError::internal)?;
    let revoked = revocations.is_some_and(|r| {
        r.is_revoked(&env.content_id())
            || doc
                .artifacts
                .iter()
                .any(|a| r.revoked_hashes.iter().any(|h| h.0[..] == a.sha256.0[..]))
    });
    Ok(!revoked && unix_now() < doc.expires_at)
}

async fn offered(
    tx: &mut repo::Tx<'_>,
    seq: i64,
    envelope: &[u8],
    agent: Option<Uuid>,
) -> Result<bool, ApiError> {
    if rollout::progress(tx, seq, false).await?.is_none() {
        return Ok(true);
    }
    let Some(agent) = agent else { return Ok(false) };
    let Some(version) = rollout::agent_version(tx, agent).await? else {
        return Ok(false);
    };
    // An agent that has it already takes no place in a stage.
    if !fleet::is_older(&version, &fleet::release_version(envelope)?) {
        return Ok(true);
    }
    match rollout::decide(tx, seq, agent).await? {
        Decision::Offer => Ok(true),
        Decision::Wait => Ok(false),
        Decision::PausedNow => {
            tracing::warn!(seq, "agent rollout paused: too many PCs did not update");
            repo::insert_audit(
                tx,
                "api",
                "rollout.pause",
                None,
                &format!("release:{seq}"),
                &serde_json::json!({"automatic": true}),
            )
            .await?;
            Ok(false)
        }
    }
}

async fn respond(pool: &PgPool, subject: &str, reply: &str) -> Result<Vec<u8>, ApiError> {
    if subject == TRUST_SUBJECT {
        trust_reply(pool).await
    } else {
        release_reply(pool, reply).await
    }
}

async fn serve(client: async_nats::Client, pool: PgPool, subject: &'static str) {
    let mut sub = match client
        .queue_subscribe(subject, QUEUE_GROUP.to_owned())
        .await
    {
        Ok(s) => s,
        Err(err) => {
            tracing::error!(%err, subject, "cannot subscribe distribution responder");
            return;
        }
    };
    tracing::info!(subject, "distribution responder running");
    let permits = Arc::new(Semaphore::new(MAX_IN_FLIGHT));
    while let Some(msg) = sub.next().await {
        let Some(reply) = msg.reply else { continue };
        let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
            tracing::warn!(subject, "distribution responder busy; request dropped");
            continue;
        };
        let (client, pool) = (client.clone(), pool.clone());
        tokio::spawn(async move {
            match respond(&pool, subject, &reply).await {
                Ok(body) => {
                    if let Err(err) = client.publish(reply, body.into()).await {
                        tracing::warn!(%err, subject, "distribution reply not sent");
                    }
                }
                Err(_) => tracing::error!(subject, "distribution reply failed"),
            }
            drop(permit);
        });
    }
    tracing::warn!(subject, "distribution responder stopped");
}

/// Start both responders on the state's NATS client. `None` without a
/// client.
pub fn spawn(state: &AppState) -> Option<Vec<JoinHandle<()>>> {
    let client = state.nats.clone()?;
    Some(
        [TRUST_SUBJECT, RELEASE_SUBJECT]
            .into_iter()
            .map(|subject| tokio::spawn(serve(client.clone(), state.pool.clone(), subject)))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_agent_comes_from_the_inbox() {
        let id = Uuid::from_u128(7);
        assert_eq!(asking_agent(&format!("_INBOX_{id}.abc.1")), Some(id));
        for other in ["_INBOX.abc", "_INBOX_x.abc", "agent.7", ""] {
            assert_eq!(asking_agent(other), None, "{other}");
        }
    }
}
