//! Files on this PC, on servers and in guests (over SFTP): pick a system on the left, browse
//! its folders on the right, copy and move between any two with progress. Files dragged from
//! the system's file manager are uploaded into the folder they are dropped on.

use std::collections::{HashMap, HashSet};

use devbench_core::files::{Drive, Entry, Listing, Location, Progress, local_downloads};
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::issues::now;
use crate::machines::{Machines, State, bytes};
use crate::theme::{Look, Palette, color, size};

/// A system's key, to remember its folder and drives: "local", "m:<id>", "v:<id>:<vm>".
pub fn key(loc: &Location) -> String {
    match loc {
        Location::Local => "local".into(),
        Location::Remote { machine, vm: None } => format!("m:{machine}"),
        Location::Remote { machine, vm: Some(vm) } => format!("v:{machine}:{vm}"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Size,
    Modified,
}

/// The entries shown: matching the filter, folders first, then by the chosen column.
pub fn visible<'a>(entries: &'a [Entry], filter: &str, by: SortBy, asc: bool) -> Vec<&'a Entry> {
    let filter = filter.trim().to_lowercase();
    let mut v: Vec<&Entry> =
        entries.iter().filter(|e| filter.is_empty() || e.name.to_lowercase().contains(&filter)).collect();
    v.sort_by(|a, b| {
        let order = match by {
            SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortBy::Size => a.size.cmp(&b.size),
            SortBy::Modified => a.modified.cmp(&b.modified),
        };
        b.is_dir.cmp(&a.is_dir).then(if asc { order } else { order.reverse() })
    });
    v
}

/// A click on row `index` of `shown`: alone selects it, with Ctrl adds or removes it, with Shift
/// selects the range from the last plain click.
pub fn click(
    selected: &mut HashSet<String>,
    anchor: &mut Option<usize>,
    shown: &[String],
    index: usize,
    ctrl: bool,
    shift: bool,
) {
    let Some(path) = shown.get(index) else { return };
    match (shift, ctrl) {
        (true, _) => {
            let from = anchor.unwrap_or(index).min(shown.len().saturating_sub(1));
            let (a, b) = (from.min(index), from.max(index));
            if !ctrl {
                selected.clear();
            }
            selected.extend(shown[a..=b].iter().cloned());
        }
        (false, true) => {
            if !selected.remove(path) {
                selected.insert(path.clone());
            }
            *anchor = Some(index);
        }
        (false, false) => {
            selected.clear();
            selected.insert(path.clone());
            *anchor = Some(index);
        }
    }
}

/// When a file changed: "5m", "3h", "2d" while recent, else its date (UTC).
pub fn modified_text(secs: u64, now: u64) -> String {
    if secs == 0 {
        return String::new();
    }
    let ago = now.saturating_sub(secs);
    match ago {
        0..60 => "now".into(),
        60..3600 => format!("{}m ago", ago / 60),
        3600..86_400 => format!("{}h ago", ago / 3600),
        86_400..604_800 => format!("{}d ago", ago / 86_400),
        _ => {
            // Howard Hinnant's civil_from_days.
            let z = (secs / 86_400) as i64 + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z - era * 146_097;
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = doy - (153 * mp + 2) / 5 + 1;
            let m = if mp < 10 { mp + 3 } else { mp - 9 };
            let y = yoe + era * 400 + i64::from(m <= 2);
            format!("{y}-{m:02}-{d:02}")
        }
    }
}

/// The last part of a path, on any system.
pub fn file_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(path)
}

/// A system the page offers.
struct System {
    loc: Location,
    label: String,
    /// Why it cannot be browsed now.
    unavailable: Option<String>,
    dot: u32,
    guest: bool,
    /// Its colour key (empty: follows the label); None for this PC.
    color: Option<String>,
}

/// What Ctrl+C or Ctrl+X took.
#[derive(Clone)]
struct Clip {
    from: Location,
    paths: Vec<String>,
    cut: bool,
}

/// Files being dragged inside the app.
#[derive(Clone)]
pub struct DraggedFiles {
    from: Location,
    paths: Vec<String>,
}

struct DragLabel(String);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        div()
            .px_2()
            .py_1()
            .rounded(size::RADIUS)
            .bg(color(p.raised))
            .border_1()
            .border_color(color(p.border_strong))
            .text_xs()
            .child(self.0.clone())
    }
}

struct Job {
    id: String,
    label: String,
    progress: Progress,
    /// "running", "done", "failed", "cancelled".
    state: &'static str,
    error: Option<String>,
    /// Said when it is done, e.g. where a download went.
    done_note: Option<String>,
}

pub struct FilesView {
    machines: Entity<Machines>,
    system: Location,
    /// The last folder per system, so switching back lands where you were.
    folders: HashMap<String, String>,
    listing: Option<Listing>,
    loading: bool,
    error: Option<String>,
    history: Vec<String>,
    selected: HashSet<String>,
    anchor: Option<usize>,
    sort: (SortBy, bool),
    filter: Entity<InputState>,
    path: Entity<InputState>,
    drives: HashMap<String, Vec<Drive>>,
    clip: Option<Clip>,
    jobs: Vec<Job>,
    next_job: u64,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl FilesView {
    pub fn new(machines: Entity<Machines>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let path = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&filter, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.anchor = None;
                    cx.notify();
                }
            }),
            cx.subscribe_in(&path, window, |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let to = input.read(cx).value().trim().to_string();
                    if !to.is_empty() {
                        this.open(Some(to), true, window, cx);
                    }
                }
            }),
            cx.observe(&machines, |_, _, cx| cx.notify()),
        ];
        let mut view = FilesView {
            machines,
            system: Location::Local,
            folders: HashMap::new(),
            listing: None,
            loading: false,
            error: None,
            history: Vec::new(),
            selected: HashSet::new(),
            anchor: None,
            sort: (SortBy::Name, true),
            filter,
            path,
            drives: HashMap::new(),
            clip: None,
            jobs: Vec::new(),
            next_job: 1,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        view.choose(Location::Local, window, cx);
        view
    }

    fn systems(&self, cx: &App) -> Vec<System> {
        let p = &Look::get(cx).palette;
        let machines = self.machines.read(cx);
        let now = std::time::Instant::now();
        let mut list = vec![System {
            loc: Location::Local,
            label: "This PC".into(),
            unavailable: None,
            dot: p.done,
            guest: false,
            color: None,
        }];
        for m in &machines.config.machines {
            let live = machines.live.get(&m.id);
            let state = live.map_or(State::Checking, |l| l.state(now));
            let up = matches!(state, State::Online | State::NotResponding(_));
            list.push(System {
                loc: Location::Remote { machine: m.id.clone(), vm: None },
                label: m.name.clone(),
                unavailable: (!up && state != State::Checking).then(|| format!("{} is off.", m.name)),
                dot: if up { p.done } else { p.ended },
                guest: false,
                color: Some(m.color.clone()),
            });
            for vm in &m.vms {
                let running = live
                    .and_then(|l| l.status.as_ref())
                    .and_then(|s| s.vms.iter().find(|v| v.id == vm.id))
                    .is_some_and(|v| v.running);
                let unavailable = if vm.guest_ssh_user.trim().is_empty() {
                    Some(format!("{} has no SSH user for its guest.", vm.name))
                } else if !running {
                    Some(format!("{} is not running.", vm.name))
                } else {
                    None
                };
                list.push(System {
                    loc: Location::Remote { machine: m.id.clone(), vm: Some(vm.id.clone()) },
                    label: vm.name.clone(),
                    unavailable,
                    dot: if running { p.done } else { p.ended },
                    guest: true,
                    color: Some(vm.color.clone()),
                });
            }
        }
        list
    }

    fn label_of(&self, loc: &Location, cx: &App) -> String {
        self.systems(cx).into_iter().find(|s| s.loc == *loc).map_or_else(String::new, |s| s.label)
    }

    /// Shows a system, in the folder last open there.
    pub fn choose(&mut self, loc: Location, window: &mut Window, cx: &mut Context<Self>) {
        let k = key(&loc);
        self.system = loc.clone();
        self.listing = None;
        self.history.clear();
        self.selected.clear();
        self.anchor = None;
        let folder = self.folders.get(&k).cloned();
        self.open(folder, false, window, cx);
        if !self.drives.contains_key(&k) {
            let task = self.machines.read(cx).drives(&loc, cx);
            cx.spawn(async move |this, cx| {
                let drives = task.await.unwrap_or_default();
                this.update(cx, |this, cx| {
                    this.drives.insert(k, drives);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// Opens a folder (`None`: the home folder); `push` keeps the current one for Back.
    fn open(&mut self, path: Option<String>, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        if push && let Some(current) = self.listing.as_ref().map(|l| l.path.clone()) {
            self.history.push(current);
        }
        self.loading = true;
        cx.notify();
        let loc = self.system.clone();
        let task = self.machines.read(cx).list(&loc, path, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                // Another system was chosen meanwhile.
                if this.system != loc {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(listing) => {
                        this.folders.insert(key(&loc), listing.path.clone());
                        this.path.update(cx, |input, cx| input.set_value(listing.path.clone(), window, cx));
                        this.selected.retain(|p| listing.entries.iter().any(|e| e.path == *p));
                        this.listing = Some(listing);
                        this.error = None;
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.listing.as_ref().map(|l| l.path.clone());
        self.open(path, false, window, cx);
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.history.pop() {
            self.open(Some(path), false, window, cx);
        }
    }

    fn up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(parent) = self.listing.as_ref().and_then(|l| l.parent.clone()) {
            self.open(Some(parent), true, window, cx);
        }
    }

    fn shown(&self, cx: &App) -> Vec<Entry> {
        let Some(listing) = &self.listing else { return Vec::new() };
        let filter = self.filter.read(cx).value();
        visible(&listing.entries, &filter, self.sort.0, self.sort.1).into_iter().cloned().collect()
    }

    fn selection(&self, cx: &App) -> Vec<Entry> {
        self.shown(cx).into_iter().filter(|e| self.selected.contains(&e.path)).collect()
    }

    fn activate(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        if entry.is_dir {
            self.selected.clear();
            self.anchor = None;
            self.open(Some(entry.path.clone()), true, window, cx);
        } else if self.system == Location::Local {
            cx.open_with_system(std::path::Path::new(&entry.path));
        } else {
            self.download(vec![entry.path.clone()], window, cx);
        }
    }

    // ---- Changes ----------------------------------------------------------------------------

    /// Runs a change on the current system, then shows the folder again.
    fn change(&mut self, task: Task<anyhow::Result<()>>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                if let Err(e) = result {
                    window.push_notification(Notification::error(format!("{e:#}")), cx);
                }
                this.refresh(window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Asks for a name, then runs `then` with it.
    fn ask_name(
        &mut self,
        title: &'static str,
        initial: String,
        ok: &'static str,
        then: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(initial));
        let this = cx.entity().downgrade();
        let then = std::rc::Rc::new(then);
        let submit = {
            let (input, this, then) = (input.clone(), this.clone(), then.clone());
            move |window: &mut Window, cx: &mut App| {
                let name = input.read(cx).value().trim().to_string();
                if name.is_empty() {
                    return;
                }
                window.close_dialog(cx);
                let then = then.clone();
                this.update(cx, |v, cx| then(v, name, window, cx)).ok();
            }
        };
        let enter = submit.clone();
        cx.subscribe_in(&input, window, move |_, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                enter(window, cx);
            }
        })
        .detach();
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            let submit = submit.clone();
            dialog.title(title).w(px(420.)).child(
                v_flex().gap_3().child(Input::new(&input).small()).child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("name-cancel")
                                .small()
                                .ghost()
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("name-ok")
                                .small()
                                .primary()
                                .label(ok)
                                .on_click(move |_, window, cx| submit(window, cx)),
                        ),
                ),
            )
        });
    }

    fn new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.listing.as_ref().map(|l| l.path.clone()) else { return };
        self.ask_name(
            "New folder",
            String::new(),
            "Create",
            move |this, name, window, cx| {
                let path = join(&this.system, &dir, &name);
                let task = this.machines.read(cx).mkdir(&this.system, path, cx);
                this.change(task, window, cx);
            },
            window,
            cx,
        );
    }

    fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.selection(cx).into_iter().next() else { return };
        let Some(dir) = self.listing.as_ref().map(|l| l.path.clone()) else { return };
        self.ask_name(
            "Rename",
            entry.name.clone(),
            "Rename",
            move |this, name, window, cx| {
                if name == entry.name {
                    return;
                }
                let to = join(&this.system, &dir, &name);
                let task = this.machines.read(cx).rename(&this.system, entry.path.clone(), to, cx);
                this.change(task, window, cx);
            },
            window,
            cx,
        );
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.selection(cx);
        if chosen.is_empty() {
            return;
        }
        let what = match chosen.as_slice() {
            [one] => format!("“{}”", one.name),
            many => format!("{} items", many.len()),
        };
        let folders = chosen.iter().any(|e| e.is_dir);
        let (this, paths) = (cx.entity().downgrade(), chosen.into_iter().map(|e| e.path).collect::<Vec<_>>());
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, paths) = (this.clone(), paths.clone());
            alert
                .title(format!("Delete {what}?"))
                .description(if folders {
                    "Folders are deleted with everything in them. There is no bin to get them back from."
                } else {
                    "There is no bin to get them back from."
                })
                .confirm()
                .ok_text("Delete")
                .on_ok(move |_, window, cx| {
                    let paths = paths.clone();
                    this.update(cx, |v, cx| {
                        let task = v.machines.read(cx).remove(&v.system, paths, cx);
                        v.change(task, window, cx);
                    })
                    .ok();
                    true
                })
        });
    }

    fn copy_selection(&mut self, cut: bool, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.selection(cx);
        if chosen.is_empty() {
            return;
        }
        let what = match chosen.as_slice() {
            [one] => one.name.clone(),
            many => format!("{} items", many.len()),
        };
        self.clip = Some(Clip { from: self.system.clone(), paths: chosen.into_iter().map(|e| e.path).collect(), cut });
        let text = if cut { format!("Cut {what}.") } else { format!("Copied {what}.") };
        window.push_notification(Notification::new().message(text), cx);
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(clip), Some(dest)) = (self.clip.clone(), self.listing.as_ref().map(|l| l.path.clone())) else {
            return;
        };
        if clip.cut {
            self.clip = None;
        }
        let to = self.system.clone();
        self.transfer(clip.from, clip.paths, to, dest, clip.cut, None, window, cx);
    }

    /// Copies the chosen files from a server or guest into this PC's Downloads folder.
    fn download(&mut self, paths: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dest) = local_downloads() else { return };
        let note = format!("Saved to {dest}");
        let from = self.system.clone();
        self.transfer(from, paths, Location::Local, dest, false, Some(note), window, cx);
    }

    /// Starts a copy or move; it shows in the transfers below until cleared.
    #[allow(clippy::too_many_arguments)]
    fn transfer(
        &mut self,
        from: Location,
        sources: Vec<String>,
        to: Location,
        dest: String,
        move_files: bool,
        done_note: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if sources.is_empty() {
            return;
        }
        let id = format!("t{}", self.next_job);
        self.next_job += 1;
        let what = match sources.as_slice() {
            [one] => file_name(one).to_string(),
            many => format!("{} items", many.len()),
        };
        let verb = if move_files { "Moving" } else { "Copying" };
        let label = format!("{verb} {what} to {}", self.label_of(&to, cx));
        let progress = Progress {
            id: id.clone(),
            current: String::new(),
            files_done: 0,
            bytes_done: 0,
            bytes_total: 0,
            state: "running",
            error: None,
        };
        self.jobs.insert(0, Job { id: id.clone(), label, progress, state: "running", error: None, done_note });
        cx.notify();
        let (task, mut updates) = self.machines.read(cx).copy(id.clone(), &from, sources, &to, dest, move_files, cx);
        // Progress while it runs.
        let job = id.clone();
        cx.spawn(async move |this, cx| {
            while let Some(p) = updates.recv().await {
                let ok = this.update(cx, |this, cx| {
                    if let Some(j) = this.jobs.iter_mut().find(|j| j.id == job) {
                        j.progress = p;
                    }
                    cx.notify();
                });
                if ok.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                let Some(j) = this.jobs.iter_mut().find(|j| j.id == id) else { return };
                match result {
                    Ok(()) => {
                        j.state = "done";
                        if let Some(note) = j.done_note.clone() {
                            window.push_notification(Notification::success(note), cx);
                        }
                    }
                    Err(e) if format!("{e:#}").contains("cancelled") => j.state = "cancelled",
                    Err(e) => {
                        j.state = "failed";
                        j.error = Some(format!("{e:#}"));
                    }
                }
                this.refresh(window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Where a drop onto another system goes: the folder last open there, else its home.
    fn drop_on_system(&mut self, files: &DraggedFiles, to: Location, window: &mut Window, cx: &mut Context<Self>) {
        if files.from == to {
            return;
        }
        let task = self.machines.read(cx).list(&to, self.folders.get(&key(&to)).cloned(), cx);
        let files = files.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(l) => this.transfer(files.from, files.paths, to, l.path, false, None, window, cx),
                Err(e) => window.push_notification(Notification::error(format!("{e:#}")), cx),
            })
            .ok();
        })
        .detach();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let m = &k.modifiers;
        let ctrl = m.control || m.platform;
        let shown = self.shown(cx);
        match k.key.as_str() {
            "delete" => self.delete(window, cx),
            "f2" => self.rename(window, cx),
            "f5" => self.refresh(window, cx),
            "backspace" => self.back(window, cx),
            "left" if m.alt => self.back(window, cx),
            "up" if m.alt => self.up(window, cx),
            "enter" => {
                if let Some(e) = self.selection(cx).into_iter().next() {
                    self.activate(&e, window, cx);
                }
            }
            "a" if ctrl => self.selected = shown.iter().map(|e| e.path.clone()).collect(),
            "c" if ctrl => self.copy_selection(false, window, cx),
            "x" if ctrl => self.copy_selection(true, window, cx),
            "v" if ctrl => self.paste(window, cx),
            "down" | "up" if !shown.is_empty() => {
                let last = self.anchor.unwrap_or(0);
                let next = if k.key == "down" { (last + 1).min(shown.len() - 1) } else { last.saturating_sub(1) };
                let paths: Vec<String> = shown.iter().map(|e| e.path.clone()).collect();
                if self.selected.is_empty() {
                    click(&mut self.selected, &mut self.anchor, &paths, 0, false, false);
                } else {
                    click(&mut self.selected, &mut self.anchor, &paths, next, false, m.shift);
                    if !m.shift {
                        self.anchor = Some(next);
                    }
                }
                self.scroll.scroll_to_item(self.anchor.unwrap_or(0));
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    // ---- Drawing ----------------------------------------------------------------------------

    fn systems_column(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let systems = self.systems(cx);
        let drives = self.drives.get(&key(&self.system)).cloned().unwrap_or_default();
        let current = self.listing.as_ref().map(|l| l.path.clone()).unwrap_or_default();
        v_flex()
            .id("file-systems")
            .w(px(200.))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(color(p.border))
            .p_1p5()
            .gap_px()
            .text_sm()
            .children(systems.into_iter().enumerate().map(|(i, s)| {
                let on = s.loc == self.system;
                let (loc, drop_loc) = (s.loc.clone(), s.loc.clone());
                let blocked = s.unavailable.clone();
                h_flex()
                    .id(("file-system", i))
                    .h(size::ROW)
                    .px_1p5()
                    .when(s.guest, |d| d.pl(px(22.)))
                    .gap_2()
                    .rounded(size::RADIUS)
                    .cursor_pointer()
                    .when(on, |d| d.bg(color(p.active)))
                    .when(!on, |d| d.hover(|d| d.bg(color(p.hover))))
                    .when(blocked.is_some(), |d| d.text_color(color(p.muted)))
                    .child(div().size(px(6.)).flex_shrink_0().rounded_full().bg(color(s.dot)))
                    .child(match &s.color {
                        Some(c) => crate::identity::tile(&s.label, c, 18., p).into_any_element(),
                        None => div()
                            .size(px(18.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Icon::new(gpui_kit::assets::IconName::Monitor).size_3p5().text_color(color(p.muted)))
                            .into_any_element(),
                    })
                    .child(div().flex_1().min_w_0().truncate().child(s.label))
                    .drag_over::<DraggedFiles>(|style, _, _, cx| style.bg(color(Look::get(cx).palette.active)))
                    .on_drop(cx.listener(move |this, files: &DraggedFiles, window, cx| {
                        this.drop_on_system(files, drop_loc.clone(), window, cx)
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| match &blocked {
                        Some(why) => window.push_notification(Notification::new().message(why.clone()), cx),
                        None => this.choose(loc.clone(), window, cx),
                    }))
            }))
            .when(!drives.is_empty(), |d| {
                d.child(div().h(px(12.))).children(drives.into_iter().enumerate().map(|(i, drive)| {
                    let on = current == drive.path;
                    let label = if drive.label.is_empty() { drive.path.clone() } else { drive.label.clone() };
                    let free = (drive.total > 0).then(|| format!("{} free", bytes(drive.free)));
                    let path = drive.path.clone();
                    h_flex()
                        .id(("drive", i))
                        .h(size::ROW)
                        .px_1p5()
                        .gap_2()
                        .rounded(size::RADIUS)
                        .cursor_pointer()
                        .when(on, |d| d.bg(color(p.active)))
                        .when(!on, |d| d.hover(|d| d.bg(color(p.hover))))
                        .child(Icon::new(IconName::HardDrive).size_3p5().text_color(color(p.muted)))
                        .child(div().flex_1().min_w_0().truncate().child(label))
                        .children(free.map(|f| div().text_xs().text_color(color(p.faint)).child(f)))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.open(Some(path.clone()), true, window, cx)),
                        )
                }))
            })
    }

    fn toolbar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let has_parent = self.listing.as_ref().is_some_and(|l| l.parent.is_some());
        h_flex()
            .flex_shrink_0()
            .h(size::ROW + px(10.))
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(color(p.border))
            .child(
                Button::new("files-back")
                    .small()
                    .ghost()
                    .icon(IconName::ArrowLeft)
                    .tooltip("Back")
                    .disabled(self.history.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.back(window, cx))),
            )
            .child(
                Button::new("files-up")
                    .small()
                    .ghost()
                    .icon(IconName::ArrowUp)
                    .tooltip("Up")
                    .disabled(!has_parent)
                    .on_click(cx.listener(|this, _, window, cx| this.up(window, cx))),
            )
            .child(div().flex_1().min_w_0().child(Input::new(&self.path).small()))
            .child(div().w(px(160.)).child(Input::new(&self.filter).small().cleanable(true)))
            .child(
                Button::new("files-new-folder")
                    .small()
                    .ghost()
                    .icon(IconName::FolderOpen)
                    .tooltip("New folder")
                    .on_click(cx.listener(|this, _, window, cx| this.new_folder(window, cx))),
            )
            .child(
                Button::new("files-refresh")
                    .small()
                    .ghost()
                    .icon(IconName::RefreshCw)
                    .tooltip("Refresh (F5)")
                    .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
            )
    }

    fn header(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let (by, asc) = self.sort;
        let column = |id: &'static str, label: &'static str, which: SortBy, cx: &mut Context<Self>| {
            let arrow = if by == which { if asc { " ↑" } else { " ↓" } } else { "" };
            div()
                .id(id)
                .cursor_pointer()
                .hover(|d| d.text_color(color(p.text)))
                .child(format!("{label}{arrow}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sort = if this.sort.0 == which { (which, !this.sort.1) } else { (which, true) };
                    cx.notify();
                }))
        };
        h_flex()
            .flex_shrink_0()
            .h(px(26.))
            .px_3()
            .gap_3()
            .border_b_1()
            .border_color(color(p.border))
            .text_xs()
            .text_color(color(p.faint))
            .child(div().flex_1().min_w_0().child(column("sort-name", "Name", SortBy::Name, cx)))
            .child(div().w(px(90.)).flex().justify_end().child(column("sort-size", "Size", SortBy::Size, cx)))
            .child(div().w(px(110.)).flex().justify_end().child(column(
                "sort-modified",
                "Modified",
                SortBy::Modified,
                cx,
            )))
    }

    fn rows(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.shown(cx);
        let paths: Vec<String> = shown.iter().map(|e| e.path.clone()).collect();
        let now = now();
        let here = self.listing.as_ref().map(|l| l.path.clone());
        let remote = self.system != Location::Local;
        let empty = shown.is_empty() && !self.loading && self.error.is_none();
        v_flex()
            .id("file-rows")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .py_1()
            // Files from the system's file manager land in the folder shown.
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(color(Look::get(cx).palette.hover)))
            .on_drop(cx.listener(move |this, dropped: &ExternalPaths, window, cx| {
                let Some(dest) = this.listing.as_ref().map(|l| l.path.clone()) else { return };
                let sources = dropped.paths().iter().map(|p| p.display().to_string()).collect();
                let to = this.system.clone();
                this.transfer(Location::Local, sources, to, dest, false, None, window, cx);
            }))
            .when(empty, |d| {
                let text =
                    if self.filter.read(cx).value().is_empty() { "This folder is empty." } else { "Nothing matches." };
                d.child(div().px_3().py_2().text_sm().text_color(color(p.faint)).child(text))
            })
            .children(shown.into_iter().enumerate().map(|(i, entry)| {
                let on = self.selected.contains(&entry.path);
                let paths = paths.clone();
                let dragged = DraggedFiles {
                    from: self.system.clone(),
                    paths: if on {
                        self.selection(cx).into_iter().map(|e| e.path).collect()
                    } else {
                        vec![entry.path.clone()]
                    },
                };
                let drag_text = match dragged.paths.as_slice() {
                    [one] => file_name(one).to_string(),
                    many => format!("{} items", many.len()),
                };
                let (open_entry, menu_entry, drop_dir) = (entry.clone(), entry.clone(), entry.path.clone());
                let this = cx.entity().downgrade();
                let can_paste = self.clip.is_some() && here.is_some();
                h_flex()
                    .id(("file", i))
                    .h(px(28.))
                    .mx_1()
                    .px_2()
                    .gap_3()
                    .rounded(size::RADIUS)
                    .text_sm()
                    .when(on, |d| d.bg(color(p.active)))
                    .when(!on, |d| d.hover(|d| d.bg(color(p.hover))))
                    .child(
                        Icon::new(if entry.is_dir { IconName::Folder } else { IconName::File })
                            .size_4()
                            .text_color(color(p.muted)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(entry.name.clone()))
                    .child(
                        div()
                            .w(px(90.))
                            .flex()
                            .justify_end()
                            .text_xs()
                            .text_color(color(p.faint))
                            .child(if entry.is_dir { String::new() } else { bytes(entry.size) }),
                    )
                    .child(
                        div()
                            .w(px(110.))
                            .flex()
                            .justify_end()
                            .text_xs()
                            .text_color(color(p.faint))
                            .child(modified_text(entry.modified, now)),
                    )
                    .on_drag(dragged, move |_, _, _, cx| cx.new(|_| DragLabel(drag_text.clone())))
                    .when(entry.is_dir, |d| {
                        d.drag_over::<DraggedFiles>(|style, _, _, cx| style.bg(color(Look::get(cx).palette.active)))
                            .on_drop(cx.listener(move |this, files: &DraggedFiles, window, cx| {
                                if files.paths.contains(&drop_dir) {
                                    return;
                                }
                                // Inside one system dragging moves, like a file manager; Shift copies.
                                let same = files.from == this.system;
                                let move_files = same && !window.modifiers().shift;
                                let to = this.system.clone();
                                this.transfer(
                                    files.from.clone(),
                                    files.paths.clone(),
                                    to,
                                    drop_dir.clone(),
                                    move_files,
                                    None,
                                    window,
                                    cx,
                                );
                            }))
                    })
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            if !this.selected.contains(&paths[i]) {
                                click(&mut this.selected, &mut this.anchor, &paths, i, false, false);
                                cx.notify();
                            }
                        }),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        if event.click_count() >= 2 {
                            this.activate(&open_entry, window, cx);
                            return;
                        }
                        let m = event.modifiers();
                        let paths: Vec<String> = this.shown(cx).iter().map(|e| e.path.clone()).collect();
                        click(&mut this.selected, &mut this.anchor, &paths, i, m.control || m.platform, m.shift);
                        cx.notify();
                    }))
                    .context_menu(move |menu, _, _| {
                        let item =
                            |label: &'static str, f: fn(&mut FilesView, &mut Window, &mut Context<FilesView>)| {
                                let this = this.clone();
                                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                    this.update(cx, |v, cx| f(v, window, cx)).ok();
                                })
                            };
                        let open = {
                            let (this, entry) = (this.clone(), menu_entry.clone());
                            PopupMenuItem::new("Open").on_click(move |_, window, cx| {
                                this.update(cx, |v, cx| v.activate(&entry, window, cx)).ok();
                            })
                        };
                        let menu = menu.item(open);
                        let menu = if remote {
                            menu.item(item("Download to this PC", |v, window, cx| {
                                let paths = v.selection(cx).into_iter().map(|e| e.path).collect();
                                v.download(paths, window, cx);
                            }))
                        } else {
                            menu
                        };
                        let menu = menu.separator().item(item("Copy", |v, w, cx| v.copy_selection(false, w, cx)));
                        let menu = menu.item(item("Cut", |v, w, cx| v.copy_selection(true, w, cx)));
                        let menu = if can_paste { menu.item(item("Paste", FilesView::paste)) } else { menu };
                        menu.separator()
                            .item(item("Rename…", FilesView::rename))
                            .item(item("Delete…", FilesView::delete))
                    })
            }))
    }

    fn transfers(&self, p: &Palette, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.jobs.is_empty() {
            return None;
        }
        let finished = self.jobs.iter().any(|j| j.state != "running");
        Some(
            v_flex()
                .flex_shrink_0()
                .max_h(px(180.))
                .border_t_1()
                .border_color(color(p.border))
                .child(
                    h_flex()
                        .h(px(28.))
                        .px_3()
                        .text_xs()
                        .text_color(color(p.faint))
                        .child(div().flex_1().child("Transfers"))
                        .when(finished, |d| {
                            d.child(Button::new("jobs-clear").xsmall().ghost().label("Clear finished").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.jobs.retain(|j| j.state == "running");
                                    cx.notify();
                                }),
                            ))
                        }),
                )
                .child(v_flex().id("jobs").overflow_y_scroll().px_3().pb_2().gap_1().children(self.jobs.iter().map(
                    |j| {
                        let share = if j.progress.bytes_total > 0 {
                            j.progress.bytes_done as f32 / j.progress.bytes_total as f32
                        } else if j.state == "done" {
                            1.0
                        } else {
                            0.0
                        };
                        let detail = match j.state {
                            "running" if j.progress.bytes_total > 0 => {
                                format!("{} of {}", bytes(j.progress.bytes_done), bytes(j.progress.bytes_total))
                            }
                            "running" => "Starting…".into(),
                            "done" => "Done".into(),
                            "cancelled" => "Cancelled".into(),
                            _ => j.error.clone().unwrap_or_else(|| "Failed".into()),
                        };
                        let tone = if j.state == "failed" { p.danger } else { p.faint };
                        let id = j.id.clone();
                        h_flex()
                            .gap_3()
                            .text_xs()
                            .child(div().w(px(260.)).flex_shrink_0().truncate().child(j.label.clone()))
                            .child(
                                div()
                                    .w(px(120.))
                                    .h(px(4.))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(color(p.border_strong))
                                    .child(
                                        div()
                                            .h_full()
                                            .rounded_full()
                                            .bg(color(if j.state == "failed" { p.danger } else { p.muted }))
                                            .w(relative(share.clamp(0.0, 1.0))),
                                    ),
                            )
                            .child(div().flex_1().min_w_0().truncate().text_color(color(tone)).child(detail))
                            .when(j.state == "running", |d| {
                                d.child(
                                    Button::new(SharedString::from(format!("cancel-{id}")))
                                        .xsmall()
                                        .ghost()
                                        .label("Cancel")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.machines.read(cx).cancel_transfer(&id);
                                        })),
                                )
                            })
                    },
                ))),
        )
    }
}

/// A path in folder `dir` on `loc`: Windows paths locally, '/' remotely.
fn join(loc: &Location, dir: &str, name: &str) -> String {
    match loc {
        Location::Local => std::path::Path::new(dir).join(name).display().to_string(),
        Location::Remote { .. } => devbench_core::files::remote_join(dir, name),
    }
}

impl Focusable for FilesView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FilesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        let error = self.error.clone();
        h_flex().size_full().child(self.systems_column(&p, cx)).child(
            v_flex()
                .id("files")
                .flex_1()
                .min_w_0()
                .h_full()
                .track_focus(&self.focus)
                .key_context("Files")
                .on_key_down(cx.listener(Self::key_down))
                .child(self.toolbar(&p, cx))
                .child(self.header(&p, cx))
                .children(error.map(|e| div().px_3().py_2().text_xs().text_color(color(p.danger)).child(e)))
                .when(self.loading && self.listing.is_none(), |d| {
                    d.child(div().px_3().py_2().text_sm().text_color(color(p.faint)).child("Loading…"))
                })
                .child(self.rows(&p, cx))
                .children(self.transfers(&p, cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{SortBy, click, file_name, key, modified_text, visible};
    use devbench_core::files::{Entry, Location};
    use std::collections::HashSet;

    fn entry(name: &str, dir: bool, size: u64, modified: u64) -> Entry {
        Entry { name: name.into(), path: format!("/x/{name}"), is_dir: dir, size, modified }
    }

    #[test]
    fn folders_first_then_the_chosen_column() {
        let e = [entry("b.txt", false, 5, 3), entry("Zeta", true, 0, 1), entry("a.txt", false, 9, 2)];
        let names = |v: Vec<&Entry>| v.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(visible(&e, "", SortBy::Name, true)), ["Zeta", "a.txt", "b.txt"]);
        assert_eq!(names(visible(&e, "", SortBy::Size, false)), ["Zeta", "a.txt", "b.txt"]);
        assert_eq!(names(visible(&e, "", SortBy::Modified, true)), ["Zeta", "a.txt", "b.txt"]);
        assert_eq!(names(visible(&e, "", SortBy::Modified, false)), ["Zeta", "b.txt", "a.txt"]);
        assert_eq!(names(visible(&e, "TXT", SortBy::Name, true)), ["a.txt", "b.txt"]);
    }

    #[test]
    fn clicks_select_like_a_file_manager() {
        let shown: Vec<String> = (0..5).map(|i| format!("/{i}")).collect();
        let (mut sel, mut anchor) = (HashSet::new(), None);
        click(&mut sel, &mut anchor, &shown, 1, false, false);
        click(&mut sel, &mut anchor, &shown, 3, false, true);
        assert_eq!(sel.len(), 3);
        click(&mut sel, &mut anchor, &shown, 2, true, false);
        assert!(!sel.contains("/2") && sel.len() == 2);
        click(&mut sel, &mut anchor, &shown, 4, false, false);
        assert_eq!(sel, HashSet::from(["/4".to_string()]));
    }

    #[test]
    fn small_things() {
        assert_eq!(modified_text(1000, 1000 + 7200), "2h ago");
        assert_eq!(modified_text(1_764_288_000, 1_764_288_000 + 30 * 86_400), "2025-11-28");
        assert_eq!(modified_text(0, 5), "");
        assert_eq!(file_name("/srv/project/b.txt"), "b.txt");
        assert_eq!(file_name("D:\\Projects\\x\\"), "x");
        assert_eq!(key(&Location::Remote { machine: "m".into(), vm: Some("v".into()) }), "v:m:v");
    }
}
