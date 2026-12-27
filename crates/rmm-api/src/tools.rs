//! The relay's part of a live management tools session (shell `tools`).
//!
//! The browser sends one [`Request`] per text frame and gets one response per
//! text frame. The relay reads every request, so it can record each change in
//! the audit log: `tools.request` is committed before the agent sees the
//! request, `tools.result` holds the outcome with the state before and after.
//! What cannot be audited is not done: a request that cannot be recorded is
//! refused, and a result that cannot be recorded ends the session. A change
//! whose result never arrives gets a `tools.result` with outcome `unknown`.

use std::collections::BTreeMap;

use rmm_db::repo;
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::shell::ShellSessionRow;
use rmm_proto::subjects::sid_from_grant_id;
use rmm_proto::tools::{MAX_RESPONSE, Op, Request, Response, ToolError};
use serde_json::{Value, json};

use crate::ApiError;
use crate::state::AppState;

/// Requests one session may have in flight.
const MAX_PENDING: usize = 16;

/// Why a session cannot go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fatal {
    /// A result could not be written to the audit log.
    Audit,
    /// The agent sent something that is not a response.
    Protocol,
}

impl Fatal {
    /// The session's close reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Audit => "audit_unavailable",
            Self::Protocol => "bad_response",
        }
    }
}

/// State of one tools session in the relay.
#[derive(Debug)]
pub struct ToolsRelay {
    state: AppState,
    row: ShellSessionRow,
    /// Incomplete response line.
    buf: Vec<u8>,
    /// Requests without a response yet.
    pending: BTreeMap<u32, Op>,
    ready: bool,
}

fn refused(id: u32, error: ToolError) -> Value {
    json!({ "id": id, "ok": false, "error": error })
}

fn line(req: &Request) -> Option<Vec<u8>> {
    let mut out = serde_json::to_vec(req).ok()?;
    out.push(b'\n');
    Some(out)
}

impl ToolsRelay {
    /// The relay state of the session `row`.
    pub fn new(state: &AppState, row: &ShellSessionRow) -> Self {
        Self {
            state: state.clone(),
            row: row.clone(),
            buf: Vec::new(),
            pending: BTreeMap::new(),
            ready: false,
        }
    }

    /// The question sent until the agent answers for the first time.
    pub fn hello() -> Vec<u8> {
        line(&Request {
            id: 0,
            op: Op::Hello,
        })
        .unwrap_or_default()
    }

    /// Whether the agent has answered the hello.
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    async fn audit(&self, action: &str, detail: Value) -> Result<(), ApiError> {
        let mut detail = detail;
        detail["session_id"] = sid_from_grant_id(&self.row.grant_id).into();
        detail["tech_id"] = self.row.tech_id.as_str().into();
        let mut tx = begin_scoped(
            &self.state.pool,
            &Scope::Clients(vec![self.row.client_id]),
            &self.row.tech_id,
        )
        .await?;
        repo::insert_audit(
            &mut tx,
            &self.row.tech_id,
            action,
            Some(self.row.client_id),
            &format!("agent:{}", self.row.agent_id),
            &detail,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Check and record a browser frame. `Ok` is the line for the agent (the
    /// request as understood here, not the browser's bytes), `Err` the answer
    /// for the browser.
    pub async fn request(&mut self, text: &str) -> Result<Vec<u8>, Value> {
        let req: Request = serde_json::from_str(text).map_err(|e| {
            let id = serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|v| u32::try_from(v.get("id")?.as_u64()?).ok())
                .unwrap_or(0);
            refused(id, ToolError::invalid(format!("unreadable request: {e}")))
        })?;
        let id = req.id;
        if !self.ready {
            let e = ToolError::new("not_ready", "wait for the ready message");
            return Err(refused(id, e));
        }
        if id == 0 || self.pending.contains_key(&id) {
            let e = ToolError::invalid("id must be above 0 and not in use");
            return Err(refused(id, e));
        }
        if self.pending.len() >= MAX_PENDING {
            let e = ToolError::refused("too many requests are waiting");
            return Err(refused(id, e));
        }
        let Some(out) = line(&req) else {
            return Err(refused(id, ToolError::invalid("unreadable request")));
        };
        if req.op.is_write() {
            let mut detail = json!({ "request_id": id });
            // Adds `op` and `params`.
            if let (Some(d), Ok(Value::Object(op))) =
                (detail.as_object_mut(), serde_json::to_value(&req.op))
            {
                d.extend(op);
            }
            if self.audit("tools.request", detail).await.is_err() {
                tracing::error!(op = req.op.name(), "change refused: it cannot be audited");
                let e = ToolError::refused("the change could not be recorded, so it was not made");
                return Err(refused(id, e));
            }
        }
        self.pending.insert(id, req.op);
        Ok(out)
    }

    /// Take agent output; returns the frames for the browser.
    pub async fn output(&mut self, data: &[u8]) -> Result<Vec<Value>, Fatal> {
        let mut frames = Vec::new();
        let mut rest = data;
        while let Some(end) = rest.iter().position(|b| *b == b'\n') {
            self.buf.extend_from_slice(&rest[..end]);
            rest = &rest[end + 1..];
            let raw = std::mem::take(&mut self.buf);
            frames.extend(self.response(&raw).await?);
        }
        self.buf.extend_from_slice(rest);
        if self.buf.len() > MAX_RESPONSE {
            return Err(Fatal::Protocol);
        }
        Ok(frames)
    }

    async fn response(&mut self, raw: &[u8]) -> Result<Option<Value>, Fatal> {
        let r: Response = serde_json::from_slice(raw).map_err(|_| Fatal::Protocol)?;
        if r.id == 0 {
            // Any answer to the hello shows that the agent listens.
            let first = !std::mem::replace(&mut self.ready, true);
            return Ok(first.then(|| json!({ "type": "ready" })));
        }
        let Some(op) = self.pending.get(&r.id) else {
            tracing::warn!(id = r.id, "tools response without a request dropped");
            return Ok(None);
        };
        if op.is_write() {
            let detail = json!({
                "request_id": r.id,
                "op": op.name(),
                "outcome": if r.ok { "succeeded" } else { "failed" },
                "error": r.error,
                "before": r.before,
                "after": r.after,
            });
            self.audit("tools.result", detail)
                .await
                .map_err(|_| Fatal::Audit)?;
        }
        self.pending.remove(&r.id);
        serde_json::to_value(&r)
            .map(Some)
            .map_err(|_| Fatal::Protocol)
    }

    /// Whether a change has no result yet.
    pub fn is_changing(&self) -> bool {
        self.pending.values().any(Op::is_write)
    }

    /// Record the changes whose outcome will never be known.
    pub async fn finish(self, reason: &str) {
        for (id, op) in self.pending.iter().filter(|(_, op)| op.is_write()) {
            let detail = json!({
                "request_id": id,
                "op": op.name(),
                "outcome": "unknown",
                "reason": reason,
            });
            if self.audit("tools.result", detail).await.is_err() {
                tracing::error!(id, op = op.name(), "cannot audit an unfinished change");
            }
        }
    }
}
