//! What AI agents do on servers through DevBench (its MCP server): the agents connected right
//! now, and the log of their recent calls, newest first. Both are files in the config folder;
//! the view reads them again every few seconds.

use std::time::Duration;

use devbench_core::activity::Entry;
use devbench_core::agents::Agent;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::issues::{age, now};
use crate::theme::{Look, color, size};

const SHOWN: usize = 200;

/// Where an agent's call went: "srv", "win11 on srv", or nothing.
pub fn target_text(machine: &str, vm: &str) -> String {
    match (machine.is_empty(), vm.is_empty()) {
        (true, _) => String::new(),
        (false, true) => machine.to_string(),
        (false, false) => format!("{vm} on {machine}"),
    }
}

pub struct ActivityView {
    agents: Vec<Agent>,
    entries: Vec<Entry>,
    _tick: Task<()>,
}

impl ActivityView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let tick = cx.spawn(async move |this, cx| {
            loop {
                let (agents, entries) = cx
                    .background_spawn(async {
                        (devbench_core::agents::running(), devbench_core::activity::recent(SHOWN))
                    })
                    .await;
                let ok = this.update(cx, |this, cx| {
                    this.agents = agents;
                    this.entries = entries;
                    cx.notify();
                });
                if ok.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        });
        ActivityView { agents: Vec::new(), entries: Vec::new(), _tick: tick }
    }
}

impl Render for ActivityView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        let now = now();
        let label = |text: &'static str| div().pt_1().text_xs().text_color(color(p.faint)).child(text);
        let agents = self.agents.iter().map(|a| {
            let last = match (a.last_tool.is_empty(), a.last_target.is_empty()) {
                (true, _) => "no calls yet".to_string(),
                (false, true) => format!("last: {}", a.last_tool),
                (false, false) => format!("last: {} on {}", a.last_tool, a.last_target),
            };
            h_flex()
                .h(size::ROW)
                .gap_2()
                .child(div().size(size::DOT).flex_shrink_0().rounded_full().bg(color(p.done)))
                .child(div().w(px(140.)).truncate().child(if a.client.is_empty() {
                    "agent".to_string()
                } else {
                    a.client.clone()
                }))
                .child(div().flex_1().min_w_0().truncate().text_xs().text_color(color(p.muted)).child(last))
                .child(div().text_xs().text_color(color(p.faint)).child(format!("{} calls", a.calls)))
        });
        let entries = self.entries.iter().map(|e| {
            let target = target_text(&e.machine, &e.vm);
            let what = if e.summary.is_empty() { e.tool.clone() } else { e.summary.clone() };
            h_flex()
                .min_h(size::ROW)
                .gap_2()
                .text_xs()
                .child(div().w(px(36.)).flex_shrink_0().text_color(color(p.faint)).child(age(&e.time, now)))
                .child(div().size(px(6.)).flex_shrink_0().rounded_full().bg(color(if e.ok {
                    p.ended
                } else {
                    p.danger
                })))
                .child(div().w(px(120.)).flex_shrink_0().truncate().text_color(color(p.muted)).child(target))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(what))
                        .when(!e.ok && !e.error.is_empty(), |d| {
                            d.child(div().truncate().text_color(color(p.danger)).child(e.error.clone()))
                        }),
                )
        });
        v_flex()
            .gap_1()
            .text_sm()
            .child(label("Connected now"))
            .when(self.agents.is_empty(), |d| {
                d.child(
                    div().text_xs().text_color(color(p.faint)).child("No agent uses DevBench's MCP server right now."),
                )
            })
            .children(agents)
            .child(label("Recent calls"))
            .when(self.entries.is_empty(), |d| d.child(div().text_xs().text_color(color(p.faint)).child("None yet.")))
            .child(v_flex().id("activity-log").max_h(px(380.)).overflow_y_scroll().children(entries))
    }
}

pub fn open(window: &mut Window, cx: &mut App) {
    let view = cx.new(ActivityView::new);
    window.open_dialog(cx, move |dialog, _, _| dialog.title("Agent activity").w(px(640.)).child(view.clone()));
}

#[cfg(test)]
mod tests {
    use super::target_text;

    #[test]
    fn targets_in_words() {
        assert_eq!(target_text("", ""), "");
        assert_eq!(target_text("srv", ""), "srv");
        assert_eq!(target_text("srv", "win11"), "win11 on srv");
    }
}
