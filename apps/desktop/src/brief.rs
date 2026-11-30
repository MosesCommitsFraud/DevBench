//! A lane's ticket waiting for review: the agent wrote it from the user's description; the
//! user reads it, may change it, and accepts or drops it before it becomes an issue.

use devbench_proto::{Brief, LaneId, Request};
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

use crate::daemon::Daemon;
use crate::theme::{Look, color};

/// Whether a lane's ticket waits for the user.
pub fn waiting(brief: Option<&Brief>, approved: bool) -> bool {
    brief.is_some() && !approved
}

/// The "done when" points as the form shows them: one per line.
pub fn done_text(brief: &Brief) -> String {
    brief.done_when.join("\n")
}

/// The brief as the user left it, or what is missing.
pub fn from_form(title: &str, goal: &str, done: &str) -> Result<Brief, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("The ticket needs a title.".into());
    }
    let goal = goal.trim();
    if goal.is_empty() {
        return Err("Say in a sentence or two what should be true afterwards.".into());
    }
    let done_when: Vec<String> = done
        .lines()
        .map(|l| l.trim().trim_start_matches(['-', '*', '•']).trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    if done_when.is_empty() {
        return Err("Name at least one point for when it is done.".into());
    }
    Ok(Brief { title: title.to_string(), goal: goal.to_string(), done_when })
}

pub struct BriefReview {
    daemon: Entity<Daemon>,
    lane: LaneId,
    pub title: Entity<InputState>,
    goal: Entity<TextareaState>,
    done: Entity<TextareaState>,
    busy: bool,
    error: Option<String>,
}

impl BriefReview {
    pub fn new(
        daemon: Entity<Daemon>,
        lane: LaneId,
        brief: &Brief,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx).default_value(brief.title.clone()));
        let goal = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 6).default_value(brief.goal.clone()));
        let done = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 10).default_value(done_text(brief)));
        BriefReview { daemon, lane, title, goal, done, busy: false, error: None }
    }

    fn answer(&mut self, approve: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let brief = if approve {
            let (title, goal, done) =
                (self.title.read(cx).value(), self.goal.read(cx).value(), self.done.read(cx).value());
            match from_form(&title, &goal, &done) {
                Ok(b) => Some(b),
                Err(e) => {
                    self.error = Some(e);
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let task = self.daemon.read(cx).request(Request::LaneReview { lane: self.lane, approve, brief }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(_) => {
                        window.close_dialog(cx);
                        let text = if approve { "Ticket accepted." } else { "Ticket dropped." };
                        window.push_notification(Notification::success(text), cx);
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for BriefReview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        let label = |text: &'static str| div().text_xs().text_color(color(p.muted)).child(text);
        v_flex()
            .gap_3()
            .text_sm()
            .child(
                div()
                    .text_xs()
                    .text_color(color(p.faint))
                    .child("The agent wrote this ticket from your description. Change it if you like, then accept it."),
            )
            .child(v_flex().gap_1().child(label("Title")).child(Input::new(&self.title).small()))
            .child(v_flex().gap_1().child(label("Goal")).child(Textarea::new(&self.goal).small()))
            .child(
                v_flex()
                    .gap_1()
                    .child(label("Done when (one point per line)"))
                    .child(Textarea::new(&self.done).small()),
            )
            .children(self.error.clone().map(|e| div().text_xs().text_color(color(p.danger)).child(e)))
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        Button::new("drop")
                            .small()
                            .ghost()
                            .label("Drop the ticket")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.answer(false, window, cx))),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("later")
                                    .small()
                                    .ghost()
                                    .label("Later")
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("accept")
                                    .small()
                                    .primary()
                                    .label("Accept")
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| this.answer(true, window, cx))),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{done_text, from_form, waiting};
    use devbench_proto::Brief;

    #[test]
    fn a_brief_waits_until_accepted() {
        let b = Brief { title: "t".into(), goal: "g".into(), done_when: vec!["a".into()] };
        assert!(waiting(Some(&b), false));
        assert!(!waiting(Some(&b), true));
        assert!(!waiting(None, false));
    }

    #[test]
    fn the_form_round_trips_and_cleans_list_marks() {
        let b = Brief {
            title: "Fix login".into(),
            goal: "Users stay logged in.".into(),
            done_when: vec!["a".into(), "b".into()],
        };
        assert_eq!(done_text(&b), "a\nb");
        let back = from_form(" Fix login ", "Users stay logged in.", "- a\n\n* b\n").unwrap();
        assert_eq!(back, b);
    }

    #[test]
    fn every_part_is_needed() {
        assert!(from_form("", "g", "a").is_err());
        assert!(from_form("t", " ", "a").is_err());
        assert!(from_form("t", "g", "\n - \n").is_err());
    }
}
