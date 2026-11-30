//! The plans' limits (Claude Code's 5-hour window and week, Codex's windows) as the agents report
//! them: a thin bar per window with how much is used, a mark for the share of the window gone by
//! (the pace), and when it starts over. No number is ever estimated: without a report the
//! provider's reason shows instead, and a window past its reset time shows no old figure.

use devbench_proto::{LimitKind, LimitWindow, ProviderLimits, UsageProvider};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{Palette, color};

/// How much of the window has gone by, 0 to 1; None without its length or reset time, or once
/// it is over.
pub fn elapsed_share(w: &LimitWindow, now: u64) -> Option<f64> {
    let (len, resets) = (w.window_mins? * 60, w.resets_at?);
    if len == 0 || resets <= now {
        return None;
    }
    Some((len.saturating_sub(resets - now) as f64 / len as f64).clamp(0.0, 1.0))
}

/// The window started over since the report: its figure no longer holds.
pub fn expired(w: &LimitWindow, now: u64) -> bool {
    w.resets_at.is_some_and(|r| r <= now)
}

/// "2h 14m", "3d 4h", "12m", "under a minute".
pub fn left_text(resets_at: u64, now: u64) -> String {
    let s = resets_at.saturating_sub(now);
    let (d, h, m) = (s / 86_400, s % 86_400 / 3600, s % 3600 / 60);
    match (d, h, m) {
        (0, 0, 0) => "under a minute".into(),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

/// The 5-hour window for the sidebar: Claude Code's first, else another provider's, and only
/// while it holds.
pub fn session_window(limits: &[ProviderLimits], now: u64) -> Option<&LimitWindow> {
    let of = |p: UsageProvider| {
        limits
            .iter()
            .filter(|l| l.provider == p)
            .flat_map(|l| l.windows.iter())
            .find(|w| w.kind == LimitKind::Session && !expired(w, now))
    };
    of(UsageProvider::Claude).or_else(|| of(UsageProvider::Codex))
}

/// "reported 4m ago", "reported 2h ago".
pub fn reported_text(checked_at: u64, now: u64) -> String {
    match now.saturating_sub(checked_at) {
        0..60 => "reported just now".into(),
        s @ 60..3600 => format!("reported {}m ago", s / 60),
        s @ 3600..86_400 => format!("reported {}h ago", s / 3600),
        s => format!("reported {}d ago", s / 86_400),
    }
}

/// A thin bar: the used share filled, the time gone by as a fine mark.
pub fn bar(used_percent: f64, pace: Option<f64>, width: Option<Pixels>, p: &Palette) -> Div {
    let used = (used_percent / 100.0).clamp(0.0, 1.0) as f32;
    let fill = if used_percent >= 90.0 { p.danger } else { p.muted };
    div()
        .relative()
        .h(px(4.))
        .map(|d| match width {
            Some(w) => d.w(w).flex_shrink_0(),
            None => d.flex_1(),
        })
        .rounded(px(2.))
        .bg(color(p.border_strong))
        .child(div().absolute().top_0().left_0().h_full().w(relative(used)).rounded(px(2.)).bg(color(fill)))
        .children(
            pace.map(|f| div().absolute().top(px(-2.)).h(px(8.)).w(px(1.)).left(relative(f as f32)).bg(color(p.text))),
        )
}

/// The limits block of the usage page: per provider its windows, or why there are none.
pub fn section(limits: &[ProviderLimits], now: u64, p: &Palette) -> impl IntoElement + use<> {
    let p = p.clone();
    v_flex().gap_3().children(limits.iter().map(|l| {
        let mut head = vec![crate::usage::provider_name(l.provider).to_string()];
        head.extend(l.plan.clone());
        head.extend(l.checked_at.map(|at| reported_text(at, now)));
        let windows = l.windows.iter().map(|w| {
            let over = expired(w, now);
            let right = match (over, w.resets_at) {
                (true, _) => "started over, no report since".to_string(),
                (false, Some(r)) => format!("resets in {}", left_text(r, now)),
                (false, None) => String::new(),
            };
            h_flex()
                .h(px(24.))
                .gap_3()
                .text_xs()
                .child(div().w(px(80.)).flex_shrink_0().text_color(color(p.muted)).child(w.label.clone()))
                .child(if over {
                    bar(0.0, None, None, &p)
                } else {
                    bar(w.used_percent, elapsed_share(w, now), None, &p)
                })
                .child(div().w(px(40.)).flex_shrink_0().text_right().child(if over {
                    "—".to_string()
                } else {
                    format!("{:.0}%", w.used_percent)
                }))
                .child(div().w(px(200.)).flex_shrink_0().text_color(color(p.faint)).child(right))
        });
        v_flex()
            .gap_1()
            .child(div().text_xs().text_color(color(p.faint)).child(head.join(" · ")))
            .children(windows)
            .when(l.windows.is_empty(), |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(color(p.faint))
                        .child(l.unavailable.clone().unwrap_or_else(|| "No limits reported.".into())),
                )
            })
    }))
}

#[cfg(test)]
mod tests {
    use super::{elapsed_share, expired, left_text, reported_text, session_window};
    use devbench_proto::{LimitKind, LimitWindow, ProviderLimits, UsageProvider};

    fn window(kind: LimitKind, used: f64, resets_at: u64, mins: u64) -> LimitWindow {
        LimitWindow {
            id: "w".into(),
            kind,
            label: "Session".into(),
            used_percent: used,
            resets_at: Some(resets_at),
            window_mins: Some(mins),
        }
    }

    fn limits(provider: UsageProvider, windows: Vec<LimitWindow>) -> ProviderLimits {
        ProviderLimits { provider, checked_at: Some(0), plan: None, windows, unavailable: None }
    }

    #[test]
    fn the_pace_is_the_share_of_the_window_gone_by() {
        // A 5-hour window that resets in 3 hours: 2 of 5 hours are gone.
        let w = window(LimitKind::Session, 42.0, 10_000 + 3 * 3600, 300);
        assert!((elapsed_share(&w, 10_000).unwrap() - 0.4).abs() < 1e-9);
        assert_eq!(elapsed_share(&w, 10_000 + 3 * 3600), None);
        assert!(expired(&w, 10_000 + 3 * 3600));
        assert!(!expired(&w, 10_000));
        let no_length = LimitWindow { window_mins: None, ..w };
        assert_eq!(elapsed_share(&no_length, 10_000), None);
    }

    #[test]
    fn time_left_and_reports_in_words() {
        assert_eq!(left_text(100, 100), "under a minute");
        assert_eq!(left_text(100 + 12 * 60, 100), "12m");
        assert_eq!(left_text(100 + 2 * 3600 + 14 * 60, 100), "2h 14m");
        assert_eq!(left_text(100 + 3 * 86_400 + 4 * 3600 + 59, 100), "3d 4h");
        assert_eq!(reported_text(0, 30), "reported just now");
        assert_eq!(reported_text(0, 300), "reported 5m ago");
        assert_eq!(reported_text(0, 2 * 86_400), "reported 2d ago");
    }

    #[test]
    fn the_sidebar_shows_claudes_5_hours_while_they_hold() {
        let now = 1000;
        let claude = limits(
            UsageProvider::Claude,
            vec![window(LimitKind::Weekly, 10.0, now + 9000, 10_080), window(LimitKind::Session, 42.0, now + 60, 300)],
        );
        let codex = limits(UsageProvider::Codex, vec![window(LimitKind::Session, 7.0, now + 600, 300)]);
        let all = [codex.clone(), claude];
        assert_eq!(session_window(&all, now).map(|w| w.used_percent), Some(42.0));
        // Claude's window started over without a new report: Codex's is shown.
        assert_eq!(session_window(&all, now + 60).map(|w| w.used_percent), Some(7.0));
        assert_eq!(session_window(&[], now), None);
    }
}
