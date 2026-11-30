//! How much of the subscriptions' limits is used (the 5-hour window, the week), as the agents
//! report it themselves; never an estimate.
//!
//! - Claude Code tells the status line of each session (`rate_limits`, on Pro, Max and Ultra plans,
//!   after the session's first answer). devbenchd's sessions report it; the latest report counts.
//! - Codex is asked (`codex app-server`, [`codex`]).

pub mod codex;

use devbench_proto::{LimitKind, LimitWindow, ProviderLimits, UsageProvider};
use serde_json::Value;

use crate::usage::val;

/// The windows in the `rate_limits` Claude Code gives its status line: `five_hour` and `seven_day`
/// with `used_percentage` (0 to 100) and `resets_at` (seconds since 1970).
pub fn claude_windows(rate_limits: &Value) -> Vec<LimitWindow> {
    let shapes =
        [("five_hour", LimitKind::Session, "Session", 5 * 60), ("seven_day", LimitKind::Weekly, "Weekly", 7 * 24 * 60)];
    let mut windows = vec![];
    for (id, kind, label, mins) in shapes {
        let Some(window) = val::object(rate_limits.get(id)) else { continue };
        let Some(used) = val::number(window.get("used_percentage")) else { continue };
        windows.push(LimitWindow {
            id: id.into(),
            kind,
            label: label.into(),
            used_percent: used.clamp(0.0, 100.0),
            resets_at: val::number(window.get("resets_at")).filter(|r| *r > 0.0).map(|r| r as u64),
            window_mins: Some(mins),
        });
    }
    windows
}

/// Claude's limits from the latest report (when, and its windows). A window whose reset has passed
/// is over: Claude Code drops it as well, and the next report tells the new one.
pub fn claude_limits(latest: Option<&(u64, Vec<LimitWindow>)>, now: u64) -> ProviderLimits {
    let Some((at, windows)) = latest else {
        return ProviderLimits {
            provider: UsageProvider::Claude,
            checked_at: None,
            plan: None,
            windows: vec![],
            unavailable: Some(
                "Not reported yet: Claude Code tells its limits in a DevBench session after its first answer, on Pro, Max and Ultra plans."
                    .into(),
            ),
        };
    };
    let windows: Vec<_> = windows.iter().filter(|w| w.resets_at.is_none_or(|r| r > now)).cloned().collect();
    ProviderLimits {
        provider: UsageProvider::Claude,
        checked_at: Some(*at),
        plan: None,
        unavailable: windows.is_empty().then(|| {
            "The windows Claude Code last reported have reset; the next answer in a session tells the new ones.".into()
        }),
        windows,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn claudes_status_line_limits_become_windows_and_passed_ones_go() {
        let reported = json!({
            "five_hour": { "used_percentage": 23.5, "resets_at": 1_738_425_600u64 },
            "seven_day": { "used_percentage": 141.2, "resets_at": 1_738_857_600u64 },
            "spend_limit": { "used_percentage": 62.8 },
        });
        let windows = claude_windows(&reported);
        let rows: Vec<_> = windows.iter().map(|w| (w.id.as_str(), w.kind, w.used_percent, w.resets_at)).collect();
        assert_eq!(
            rows,
            [
                ("five_hour", LimitKind::Session, 23.5, Some(1_738_425_600)),
                ("seven_day", LimitKind::Weekly, 100.0, Some(1_738_857_600)),
            ]
        );
        assert!(claude_windows(&json!({})).is_empty(), "an API key has no rate_limits");

        let latest = (1_738_400_000, windows);
        assert_eq!(claude_limits(Some(&latest), 1_738_400_001).windows.len(), 2);
        // after the 5-hour reset only the week is left
        let later = claude_limits(Some(&latest), 1_738_430_000);
        assert_eq!(later.windows.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), ["seven_day"]);
        assert!(claude_limits(Some(&latest), 1_738_900_000).unavailable.is_some());
        assert!(claude_limits(None, 0).unavailable.is_some());
    }
}
