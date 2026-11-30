//! Codex's limits, asked of Codex itself (`codex app-server`): `account/read` says how it is
//! signed in, `account/rateLimits/read` how much is used.

use devbench_proto::{LimitKind, LimitWindow, ProviderLimits, UsageProvider};
use serde_json::{Map, Value, json};

use crate::programs::Search;
use crate::programs::app_server::with_codex;
use crate::time::{now_ms, secs};
use crate::usage::val;

const SESSION_MINS: u64 = 5 * 60;
const WEEK_MINS: u64 = 7 * 24 * 60;
const MONTH_MINS: u64 = 30 * 24 * 60;

fn unavailable(why: &str) -> ProviderLimits {
    ProviderLimits {
        provider: UsageProvider::Codex,
        checked_at: None,
        plan: None,
        windows: vec![],
        unavailable: Some(why.into()),
    }
}

/// Asks Codex; never fails, an answer it cannot give says why.
pub fn codex_limits(search: &Search) -> ProviderLimits {
    let Some(program) = search.which("codex") else { return unavailable("Codex is not installed.") };
    match ask(&program) {
        Ok(limits) => limits,
        Err(e) => unavailable(&format!("Codex did not tell its limits: {e}")),
    }
}

fn ask(program: &std::path::Path) -> Result<ProviderLimits, String> {
    with_codex(program, |codex| {
        let read = codex.request("account/read", json!({ "refreshToken": false }))?;
        let Some(account) = read.get("account").filter(|a| !a.is_null()) else {
            return Ok(unavailable("Codex is not signed in."));
        };
        // an API key is billed per token and has no plan limits
        if account.get("type").and_then(Value::as_str) != Some("chatgpt") {
            return Ok(unavailable("Codex is signed in with an API key, which has no plan limits."));
        }
        let answer = codex.request("account/rateLimits/read", Value::Null)?;
        Ok(codex_rate_limits(&answer, secs(now_ms())))
    })
}

fn kind_for(mins: u64) -> LimitKind {
    if mins >= MONTH_MINS {
        LimitKind::Monthly
    } else if mins >= WEEK_MINS {
        LimitKind::Weekly
    } else {
        LimitKind::Session
    }
}

fn label_for(kind: LimitKind) -> &'static str {
    match kind {
        LimitKind::Session => "Session",
        LimitKind::Weekly => "Weekly",
        LimitKind::Monthly => "Monthly",
        LimitKind::Other => "Other",
    }
}

fn reset(value: Option<&Value>) -> Option<u64> {
    val::number(value).filter(|v| *v > 0.0).map(|v| v as u64)
}

/// `primary` and `secondary` are positions, not kinds. Without a length, paid plans have a 5-hour
/// and a weekly window, Free and Go a monthly one.
fn snapshot_windows(snapshot: &Map<String, Value>) -> Vec<LimitWindow> {
    // a model's own limit is not the main allowance
    if val::string(snapshot.get("limitId")).is_some_and(|id| !id.is_empty() && id != "codex") {
        return vec![];
    }
    let monthly_plan = matches!(val::string(snapshot.get("planType")), Some("free" | "go"));
    let positions = [("primary", if monthly_plan { MONTH_MINS } else { SESSION_MINS }), ("secondary", WEEK_MINS)];
    let mut windows = vec![];
    for (id, fallback) in positions {
        let Some(window) = val::object(snapshot.get(id)) else { continue };
        let Some(used) = val::number(window.get("usedPercent")) else { continue };
        let mins = window.get("windowDurationMins").and_then(Value::as_u64).unwrap_or(fallback);
        let kind = kind_for(mins);
        windows.push(LimitWindow {
            id: id.into(),
            kind,
            label: label_for(kind).into(),
            used_percent: used.clamp(0.0, 100.0),
            resets_at: reset(window.get("resetsAt")),
            window_mins: Some(mins),
        });
    }
    if let Some(individual) = val::object(snapshot.get("individualLimit"))
        && let Some(remaining) = val::number(individual.get("remainingPercent"))
    {
        windows.push(LimitWindow {
            id: "individual".into(),
            kind: LimitKind::Monthly,
            label: "Monthly credit limit".into(),
            used_percent: (100.0 - remaining).clamp(0.0, 100.0),
            resets_at: reset(individual.get("resetsAt")),
            window_mins: None,
        });
    }
    windows
}

/// The answer to `account/rateLimits/read`.
pub fn codex_rate_limits(answer: &Value, checked_at: u64) -> ProviderLimits {
    let snapshot = val::object(answer.get("rateLimitsByLimitId"))
        .and_then(|by_id| val::object(by_id.get("codex")))
        .or_else(|| val::object(answer.get("rateLimits")));
    let Some(snapshot) = snapshot else { return unavailable("Codex named no limits.") };
    let windows = snapshot_windows(snapshot);
    ProviderLimits {
        provider: UsageProvider::Codex,
        checked_at: Some(checked_at),
        plan: val::string(snapshot.get("planType")).filter(|p| !p.is_empty()).map(str::to_string),
        unavailable: windows.is_empty().then(|| "Codex named no limits.".into()),
        windows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_become_windows_by_their_length() {
        // a free plan: one window of 30 days
        let free = json!({ "rateLimitsByLimitId": { "codex": {
            "limitId": "codex", "planType": "free",
            "primary": { "usedPercent": 3, "windowDurationMins": 43200, "resetsAt": 1_797_774_330u64 }, "secondary": null
        } } });
        let limits = codex_rate_limits(&free, 1);
        assert_eq!(limits.plan.as_deref(), Some("free"));
        let rows: Vec<_> =
            limits.windows.iter().map(|w| (w.kind, w.used_percent, w.resets_at, w.window_mins)).collect();
        assert_eq!(rows, [(LimitKind::Monthly, 3.0, Some(1_797_774_330), Some(43200))]);

        // a paid plan without lengths: 5 hours and a week
        let plus = json!({ "rateLimits": {
            "planType": "plus", "primary": { "usedPercent": 140 }, "secondary": { "usedPercent": 20.5, "resetsAt": 5 },
            "individualLimit": { "remainingPercent": 75 }
        } });
        let limits = codex_rate_limits(&plus, 1);
        let rows: Vec<_> = limits.windows.iter().map(|w| (w.kind, w.used_percent, w.window_mins)).collect();
        assert_eq!(
            rows,
            [
                (LimitKind::Session, 100.0, Some(300)),
                (LimitKind::Weekly, 20.5, Some(WEEK_MINS)),
                (LimitKind::Monthly, 25.0, None)
            ]
        );
        // a model's own limit is not the main one
        let other = json!({ "rateLimits": { "limitId": "gpt-x", "primary": { "usedPercent": 1 } } });
        assert!(codex_rate_limits(&other, 1).unavailable.is_some());
    }
}
