//! What the agents used on this host: tokens and what they would cost at API prices, from
//! devbenchd's count over the agents' own transcripts (all sessions on the host, not only
//! DevBench's). A line per provider over the period, the share of each kind of token, and tables
//! by model and by day. Asked for when the page opens, on "refresh" and when the period changes.

use std::cell::Cell;
use std::rc::Rc;

use devbench_proto::{
    PricingStatus, RepoId, Request, Response, UsageBucket, UsageCategoryCost, UsageProvider, UsageResolution,
    UsageSessionTotal, UsageSourceStatus, UsageSummary, UsageTokens, UsageWindow,
};
use gpui_kit::base::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _};

use crate::daemon::Daemon;
use crate::theme::{Look, Palette, color, size};

/// The period the page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    /// Today, by the hour.
    Today,
    /// The last n days including today, by the day.
    Days(i64),
}

const RANGES: [(Range, &str); 4] =
    [(Range::Today, "Today"), (Range::Days(7), "7 days"), (Range::Days(30), "30 days"), (Range::Days(90), "90 days")];

/// What the chart and the share bar measure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    Cost,
    Tokens,
}

/// One point on the chart's time axis: a day, or an hour of today.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    /// YYYY-MM-DD.
    pub day: String,
    /// Start of the hour (seconds since 1970); only by the hour.
    pub start: Option<u64>,
    /// "Nov 24", "14:00".
    pub label: String,
}

fn day_label(d: Date) -> String {
    d.strftime("%b %-d").to_string()
}

fn hour_label(secs: u64, tz: &TimeZone) -> String {
    Timestamp::from_second(secs as i64).map(|t| format!("{}:00", t.to_zoned(tz.clone()).hour())).unwrap_or_default()
}

fn start_of(day: Date, tz: &TimeZone) -> Option<u64> {
    day.to_zoned(tz.clone()).ok().map(|z| z.timestamp().as_second().max(0) as u64)
}

/// The window to ask devbenchd for, and the chart's slots, at `now` in `tz`. Today runs to the end
/// of the current hour; its later hours are on the axis but have no value yet.
pub fn plan(range: Range, now: Timestamp, tz: &TimeZone) -> (UsageWindow, Vec<Slot>) {
    let today = now.to_zoned(tz.clone()).date();
    let zone = tz.iana_name().unwrap_or("").to_string();
    match range {
        Range::Today => {
            let now_s = now.as_second().max(0) as u64;
            let midnight = start_of(today, tz).unwrap_or(now_s - now_s % 86_400);
            let next = today.tomorrow().ok().and_then(|d| start_of(d, tz)).unwrap_or(midnight + 86_400);
            let until = midnight + (now_s.saturating_sub(midnight) / 3600 + 1) * 3600;
            let day = today.to_string();
            let slots = (midnight..next)
                .step_by(3600)
                .map(|s| Slot { day: day.clone(), start: Some(s), label: hour_label(s, tz) })
                .collect();
            let window = UsageWindow {
                since_day: day.clone(),
                until_day: day,
                time_zone: zone,
                resolution: UsageResolution::Hour,
                since: Some(midnight),
                until: Some(until),
            };
            (window, slots)
        }
        Range::Days(n) => {
            let first = today.checked_sub((n.max(1) - 1).days()).unwrap_or(today);
            let slots: Vec<Slot> = (0..n.max(1))
                .filter_map(|i| first.checked_add(i.days()).ok())
                .map(|d| Slot { day: d.to_string(), start: None, label: day_label(d) })
                .collect();
            let window = UsageWindow {
                since_day: first.to_string(),
                until_day: today.to_string(),
                time_zone: zone,
                resolution: UsageResolution::Day,
                since: None,
                until: None,
            };
            (window, slots)
        }
    }
}

/// The slot a bucket belongs to.
fn slot_of(b: &UsageBucket, slots: &[Slot]) -> Option<usize> {
    match b.hour_start {
        Some(h) => slots.iter().position(|s| s.start.is_some_and(|st| h >= st && h < st + 3600)),
        None => slots.iter().position(|s| s.day == b.day),
    }
}

/// Everything of some buckets added up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Total {
    pub tokens: UsageTokens,
    pub cost: f64,
    pub savings: f64,
    pub category: UsageCategoryCost,
    pub fast: f64,
    pub ultrafast: f64,
    pub premium: f64,
    pub records: u64,
    pub unpriced_records: u64,
    pub unpriced_tokens: u64,
}

impl Total {
    fn add(&mut self, b: &UsageBucket) {
        let (t, u) = (&mut self.tokens, &b.tokens);
        t.uncached_input += u.uncached_input;
        t.cache_read += u.cache_read;
        t.cache_write += u.cache_write;
        t.output += u.output;
        t.reasoning += u.reasoning;
        self.cost += b.cost_usd;
        self.savings += b.cache_savings_usd;
        if let Some(c) = &b.category_cost_usd {
            self.category.input += c.input;
            self.category.cache_read += c.cache_read;
            self.category.cache_write += c.cache_write;
            self.category.output += c.output;
        }
        self.fast += b.fast_cost_usd.unwrap_or(0.0);
        self.ultrafast += b.ultrafast_cost_usd.unwrap_or(0.0);
        self.premium += b.speed_premium_usd.unwrap_or(0.0);
        self.records += b.records;
        self.unpriced_records += b.unpriced_records;
        self.unpriced_tokens += b.unpriced_tokens;
    }

    pub fn value(&self, m: Measure) -> f64 {
        match m {
            Measure::Cost => self.cost,
            Measure::Tokens => self.tokens.total() as f64,
        }
    }

    /// Input, cache reads, cache writes and output, in the measure.
    pub fn shares(&self, m: Measure) -> [f64; 4] {
        match m {
            Measure::Cost => {
                let c = &self.category;
                [c.input, c.cache_read, c.cache_write, c.output]
            }
            Measure::Tokens => {
                let t = &self.tokens;
                [t.uncached_input as f64, t.cache_read as f64, t.cache_write as f64, t.output as f64]
            }
        }
    }

    /// The cost, or "no price" when no request of it has a known price.
    pub fn cost_text(&self) -> String {
        if self.records > 0 && self.unpriced_records == self.records { "no price".into() } else { money(self.cost) }
    }
}

pub fn total<'a>(buckets: impl IntoIterator<Item = &'a UsageBucket>) -> Total {
    let mut t = Total::default();
    for b in buckets {
        t.add(b);
    }
    t
}

/// One line on the chart: a provider's value per slot; None for hours still to come.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub provider: UsageProvider,
    pub values: Vec<Option<f64>>,
}

pub fn series(summary: &UsageSummary, slots: &[Slot], measure: Measure) -> Vec<Series> {
    let mut providers: Vec<UsageProvider> = summary.buckets.iter().map(|b| b.provider).collect();
    providers.sort();
    providers.dedup();
    let until = summary.window.until;
    providers
        .into_iter()
        .map(|provider| {
            let mut values: Vec<Option<f64>> = slots
                .iter()
                .map(|s| match (s.start, until) {
                    (Some(st), Some(u)) if st >= u => None,
                    _ => Some(0.0),
                })
                .collect();
            for b in summary.buckets.iter().filter(|b| b.provider == provider) {
                if let Some(v) = slot_of(b, slots).and_then(|i| values[i].as_mut()) {
                    *v += total([b]).value(measure);
                }
            }
            Series { provider, values }
        })
        .collect()
}

/// One row of the table by model.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelRow {
    pub provider: UsageProvider,
    pub model: String,
    pub total: Total,
}

/// By model, the most expensive first (then the most tokens).
pub fn by_model(buckets: &[UsageBucket]) -> Vec<ModelRow> {
    let mut rows: Vec<ModelRow> = Vec::new();
    for b in buckets {
        match rows.iter_mut().find(|r| r.provider == b.provider && r.model == b.model) {
            Some(r) => r.total.add(b),
            None => rows.push(ModelRow { provider: b.provider, model: b.model.clone(), total: total([b]) }),
        }
    }
    rows.sort_by(|a, b| {
        b.total.cost.total_cmp(&a.total.cost).then(b.total.tokens.total().cmp(&a.total.tokens.total()))
    });
    rows
}

/// By slot, the newest first; slots without requests are left out.
pub fn by_slot(buckets: &[UsageBucket], slots: &[Slot]) -> Vec<(usize, Total)> {
    let mut totals = vec![Total::default(); slots.len()];
    for b in buckets {
        if let Some(i) = slot_of(b, slots) {
            totals[i].add(b);
        }
    }
    totals.into_iter().enumerate().filter(|(_, t)| t.records > 0).rev().collect()
}

/// One row of the table by repository: its agent sessions added up. `repo` None stands for
/// sessions outside every repository DevBench knows.
#[derive(Clone, Debug, PartialEq)]
pub struct RepoRow {
    pub repo: Option<RepoId>,
    pub sessions: u64,
    pub total: Total,
}

/// By repository, the most expensive first; the sessions outside every repository come last.
pub fn by_repo(sessions: &[UsageSessionTotal]) -> Vec<RepoRow> {
    let mut rows: Vec<RepoRow> = Vec::new();
    for s in sessions {
        let row = match rows.iter_mut().position(|r| r.repo == s.repo) {
            Some(i) => &mut rows[i],
            None => {
                rows.push(RepoRow { repo: s.repo, sessions: 0, total: Total::default() });
                rows.last_mut().expect("just pushed")
            }
        };
        row.sessions += 1;
        let (t, u) = (&mut row.total.tokens, &s.tokens);
        t.uncached_input += u.uncached_input;
        t.cache_read += u.cache_read;
        t.cache_write += u.cache_write;
        t.output += u.output;
        t.reasoning += u.reasoning;
        row.total.cost += s.cost_usd;
        row.total.records += s.records;
        row.total.unpriced_records += s.unpriced_records;
    }
    rows.sort_by(|a, b| {
        a.repo
            .is_none()
            .cmp(&b.repo.is_none())
            .then(b.total.cost.total_cmp(&a.total.cost))
            .then(b.total.tokens.total().cmp(&a.total.tokens.total()))
    });
    rows
}

pub fn money(v: f64) -> String {
    if v > 0.0 && v < 0.01 {
        return "<$0.01".into();
    }
    if v >= 1000.0 {
        return format!("${}", count(v.round() as u64));
    }
    format!("${v:.2}")
}

pub fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn tokens_text(n: u64) -> String {
    let short = |v: f64, unit: &str| {
        if v >= 100.0 { format!("{v:.0}{unit}") } else { format!("{}{unit}", format!("{v:.1}").trim_end_matches(".0")) }
    };
    match n {
        0..1000 => n.to_string(),
        1000..1_000_000 => short(n as f64 / 1e3, "k"),
        1_000_000..1_000_000_000 => short(n as f64 / 1e6, "M"),
        _ => short(n as f64 / 1e9, "B"),
    }
}

fn axis_text(v: f64, m: Measure) -> String {
    match m {
        Measure::Cost if v >= 10.0 => format!("${}", count(v.round() as u64)),
        Measure::Cost => money(v),
        Measure::Tokens => tokens_text(v.round() as u64),
    }
}

/// The top of the chart's scale: 1, 2 or 5 times a power of ten, at least `v`.
pub fn nice_max(v: f64) -> f64 {
    if v <= 0.0 || !v.is_finite() {
        return 1.0;
    }
    let step = 10f64.powf(v.log10().floor());
    let f = v / step;
    let nice = if f <= 1.0 {
        1.0
    } else if f <= 2.0 {
        2.0
    } else if f <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * step
}

/// A smooth curve through the points that never swings past them (monotone cubic,
/// Fritsch–Carlson): per segment its two control points and its end.
pub fn monotone(points: &[(f32, f32)]) -> Vec<[(f32, f32); 3]> {
    let n = points.len();
    if n < 2 {
        return Vec::new();
    }
    let d: Vec<f32> = points
        .windows(2)
        .map(|w| {
            let dx = w[1].0 - w[0].0;
            if dx == 0.0 { 0.0 } else { (w[1].1 - w[0].1) / dx }
        })
        .collect();
    let mut m = vec![0f32; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for k in 1..n - 1 {
        m[k] = if d[k - 1] * d[k] <= 0.0 { 0.0 } else { (d[k - 1] + d[k]) / 2.0 };
    }
    for k in 0..n - 1 {
        if d[k] == 0.0 {
            m[k] = 0.0;
            m[k + 1] = 0.0;
            continue;
        }
        let (a, b) = (m[k] / d[k], m[k + 1] / d[k]);
        let s = a * a + b * b;
        if s > 9.0 {
            let t = 3.0 / s.sqrt();
            m[k] = t * a * d[k];
            m[k + 1] = t * b * d[k];
        }
    }
    (0..n - 1)
        .map(|k| {
            let ((x0, y0), (x1, y1)) = (points[k], points[k + 1]);
            let h = (x1 - x0) / 3.0;
            [(x0 + h, y0 + m[k] * h), (x1 - h, y1 - m[k + 1] * h), (x1, y1)]
        })
        .collect()
}

pub(crate) fn provider_name(p: UsageProvider) -> &'static str {
    match p {
        UsageProvider::Claude => "Claude Code",
        UsageProvider::Codex => "Codex",
    }
}

/// The one place colour means something here: whose line it is.
fn provider_color(p: UsageProvider) -> u32 {
    match p {
        UsageProvider::Claude => 0xd97757,
        UsageProvider::Codex => 0x6e9bf5,
    }
}

const CHART_HEIGHT: f32 = 180.;
const AXIS_WIDTH: f32 = 56.;
const SHARE_NAMES: [&str; 4] = ["Input", "Cache read", "Cache write", "Output"];
const SHARE_OPACITY: [f32; 4] = [0.85, 0.5, 0.3, 0.65];

pub struct UsageView {
    daemon: Entity<Daemon>,
    range: Range,
    measure: Measure,
    slots: Vec<Slot>,
    summary: Option<UsageSummary>,
    loading: bool,
    error: Option<String>,
    /// Counts the requests, so only the answer to the latest one is shown.
    asked: u64,
    hover: Option<usize>,
    /// Where the chart was drawn, to find the slot under the mouse.
    plot: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The limits live with the daemon connection; a new report redraws the page.
    _observe: Subscription,
}

impl UsageView {
    pub fn new(daemon: Entity<Daemon>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&daemon, |_, _, cx| cx.notify());
        let mut view = UsageView {
            daemon,
            range: Range::Days(30),
            measure: Measure::Cost,
            slots: Vec::new(),
            summary: None,
            loading: false,
            error: None,
            asked: 0,
            hover: None,
            plot: Rc::new(Cell::new(None)),
            _observe: observe,
        };
        view.load(cx);
        view
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        let (window, slots) = plan(self.range, Timestamp::now(), &TimeZone::system());
        if slots != self.slots {
            self.summary = None;
            self.hover = None;
        }
        self.slots = slots;
        self.loading = true;
        self.error = None;
        self.asked += 1;
        let asked = self.asked;
        cx.notify();
        self.daemon.update(cx, |d, cx| d.load_limits(cx));
        let task = self.daemon.read(cx).request(Request::UsageSummary { window }, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(Response::Usage(summary)) => this.summary = Some(*summary),
                    Ok(other) => this.error = Some(format!("devbenchd answered {other:?}")),
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_range(&mut self, range: Range, cx: &mut Context<Self>) {
        if self.range != range {
            self.range = range;
            self.load(cx);
        }
    }

    fn header(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let read = self.summary.as_ref().map(|s| {
            let at = Timestamp::from_second(s.read_at as i64)
                .map(|t| t.to_zoned(TimeZone::system()).strftime("%H:%M").to_string())
                .unwrap_or_default();
            format!("read at {at} in {} ms", s.scan_ms)
        });
        h_flex()
            .flex_shrink_0()
            .h(size::ROW + px(10.))
            .px_4()
            .gap_1()
            .border_b_1()
            .border_color(color(p.border))
            .text_sm()
            .child(div().font_weight(FontWeight::MEDIUM).mr_3().child("Usage"))
            .children(RANGES.iter().enumerate().map(|(i, (range, label))| {
                let range = *range;
                Button::new(("range", i))
                    .xsmall()
                    .ghost()
                    .selected(self.range == range)
                    .label(*label)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_range(range, cx)))
            }))
            .child(div().w_3())
            .children([(Measure::Cost, "Cost"), (Measure::Tokens, "Tokens")].into_iter().map(|(m, label)| {
                Button::new(label).xsmall().ghost().selected(self.measure == m).label(label).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.measure = m;
                        cx.notify();
                    },
                ))
            }))
            .child(div().flex_1())
            .children(read.map(|r| div().text_xs().text_color(color(p.faint)).child(r)))
            .child(
                Button::new("usage-refresh")
                    .small()
                    .ghost()
                    .icon(IconName::RefreshCw)
                    .loading(self.loading)
                    .tooltip("Read again")
                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
            )
    }

    fn figures(&self, all: &Total, sessions: u64, p: &Palette) -> impl IntoElement {
        let figure = |value: String, label: String| {
            v_flex()
                .gap_0p5()
                .child(div().text_lg().font_weight(FontWeight::MEDIUM).child(value))
                .child(div().text_xs().text_color(color(p.faint)).child(label))
        };
        h_flex()
            .gap_8()
            .child(figure(all.cost_text(), "at API prices".into()))
            .child(figure(tokens_text(all.tokens.total()), "tokens".into()))
            .child(figure(count(all.records), "requests".into()))
            .child(figure(count(sessions), "sessions".into()))
            .when(all.savings > 0.0, |d| d.child(figure(money(all.savings), "saved by the cache".into())))
    }

    fn chart(&self, summary: &UsageSummary, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let lines = series(summary, &self.slots, self.measure);
        let top = nice_max(lines.iter().flat_map(|s| s.values.iter().flatten()).fold(0.0, |a: f64, b| a.max(*b)));
        let n = self.slots.len();
        let frac = move |i: usize| if n <= 1 { 0.5 } else { i as f32 / (n - 1) as f32 };
        let drawn: Vec<(Hsla, Vec<Option<f32>>)> = lines
            .iter()
            .map(|s| {
                (color(provider_color(s.provider)), s.values.iter().map(|v| v.map(|v| (v / top) as f32)).collect())
            })
            .collect();
        let (grid, guide, hover, plot) = (color(p.border), color(p.border_strong), self.hover, self.plot.clone());
        let canvas = canvas(
            |bounds, _, _| bounds,
            move |bounds, _, window, _| {
                plot.set(Some(bounds));
                let (left, top_y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let at = |x: f32, y: f32| point(px(x), px(y));
                for f in [0.0, 0.5, 1.0] {
                    let y = top_y + (1.0 - f) * (h - 1.0);
                    window.paint_quad(fill(Bounds::new(at(left, y), size(px(w), px(1.))), grid));
                }
                let x_of = |i: usize| left + frac(i) * w;
                if let Some(i) = hover {
                    window.paint_quad(fill(Bounds::new(at(x_of(i), top_y), size(px(1.), px(h))), guide));
                }
                for (c, values) in &drawn {
                    let pts: Vec<(f32, f32)> = values
                        .iter()
                        .enumerate()
                        .filter_map(|(i, v)| v.map(|v| (x_of(i), top_y + (1.0 - v) * (h - 1.0))))
                        .collect();
                    let dot = |window: &mut Window, (x, y): (f32, f32), r: f32| {
                        window.paint_quad(
                            fill(Bounds::new(at(x - r, y - r), size(px(2. * r), px(2. * r))), *c).corner_radii(px(r)),
                        )
                    };
                    if pts.len() == 1 {
                        dot(window, pts[0], 2.5);
                    }
                    if pts.len() >= 2 {
                        let segments = monotone(&pts);
                        let bottom = top_y + h - 1.0;
                        let mut area = PathBuilder::fill();
                        area.move_to(at(pts[0].0, bottom));
                        area.line_to(at(pts[0].0, pts[0].1));
                        let mut line = PathBuilder::stroke(px(1.5));
                        line.move_to(at(pts[0].0, pts[0].1));
                        for [a, b, to] in &segments {
                            area.cubic_bezier_to(at(to.0, to.1), at(a.0, a.1), at(b.0, b.1));
                            line.cubic_bezier_to(at(to.0, to.1), at(a.0, a.1), at(b.0, b.1));
                        }
                        area.line_to(at(pts[pts.len() - 1].0, bottom));
                        area.close();
                        if let Ok(path) = area.build() {
                            window.paint_path(path, c.opacity(0.08));
                        }
                        if let Ok(path) = line.build() {
                            window.paint_path(path, *c);
                        }
                    }
                    if let Some(i) = hover
                        && let Some(Some(v)) = values.get(i)
                    {
                        dot(window, (x_of(i), top_y + (1.0 - v) * (h - 1.0)), 3.0);
                    }
                }
            },
        )
        .size_full();
        let measure = self.measure;
        let y_labels = [1.0, 0.5, 0.0].map(|f| {
            div()
                .absolute()
                .right(px(8.))
                .top(px((1.0 - f) * (CHART_HEIGHT - 1.0) - 7.0))
                .text_xs()
                .text_color(color(p.faint))
                .child(axis_text(top * f as f64, measure))
        });
        let tick_every = match n {
            0..=8 => 1,
            9..=24 => {
                if self.range == Range::Today {
                    6
                } else {
                    3
                }
            }
            25..=31 => 7,
            _ => 14,
        };
        let x_labels =
            self.slots.iter().enumerate().filter(|(i, _)| i % tick_every == 0 || *i + 1 == n).map(|(i, s)| {
                let f = frac(i);
                let d = div().absolute().top_0().text_xs().text_color(color(p.faint)).child(s.label.clone());
                if f > 0.85 { d.right(relative(1.0 - f)) } else { d.left(relative(f)) }
            });
        let tooltip = hover.and_then(|i| self.slots.get(i).map(|s| (i, s))).map(|(i, slot)| {
            let f = frac(i);
            let rows = lines.iter().map(|s| {
                let v = s.values.get(i).copied().flatten().unwrap_or(0.0);
                h_flex()
                    .gap_2()
                    .child(div().size(px(6.)).rounded_full().bg(color(provider_color(s.provider))))
                    .child(div().flex_1().child(provider_name(s.provider)))
                    .child(div().pl_3().child(match measure {
                        Measure::Cost => money(v),
                        Measure::Tokens => tokens_text(v.round() as u64),
                    }))
            });
            let d = v_flex()
                .absolute()
                .top_1()
                .min_w(px(160.))
                .p_2()
                .gap_1()
                .rounded(size::RADIUS)
                .border_1()
                .border_color(color(p.border_strong))
                .bg(color(p.raised))
                .text_xs()
                .child(div().text_color(color(p.muted)).child(slot.label.clone()))
                .children(rows);
            if f > 0.5 { d.right(relative(1.0 - f)).mr_2() } else { d.left(relative(f)).ml_2() }
        });
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .h(px(CHART_HEIGHT))
                    .child(div().relative().w(px(AXIS_WIDTH)).h_full().children(y_labels))
                    .child(
                        div()
                            .id("usage-chart")
                            .relative()
                            .flex_1()
                            .h_full()
                            .child(canvas)
                            .children(tooltip)
                            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                                let Some(b) = this.plot.get() else { return };
                                let n = this.slots.len();
                                let i = if n <= 1 {
                                    0
                                } else {
                                    let f = f32::from(e.position.x - b.origin.x) / f32::from(b.size.width).max(1.0);
                                    (f.clamp(0.0, 1.0) * (n - 1) as f32).round() as usize
                                };
                                if this.hover != Some(i) {
                                    this.hover = Some(i);
                                    cx.notify();
                                }
                            }))
                            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                                if !on {
                                    this.hover = None;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(div().relative().h(px(16.)).ml(px(AXIS_WIDTH)).children(x_labels))
            .child(h_flex().ml(px(AXIS_WIDTH)).gap_4().text_xs().text_color(color(p.muted)).children(lines.iter().map(
                |s| {
                    h_flex()
                        .gap_1p5()
                        .child(div().w(px(10.)).h(px(2.)).bg(color(provider_color(s.provider))))
                        .child(provider_name(s.provider))
                },
            )))
            .into_any_element()
    }

    fn share_bar(&self, all: &Total, p: &Palette) -> impl IntoElement {
        let shares = all.shares(self.measure);
        let sum: f64 = shares.iter().sum();
        let tone = |k: usize| color(p.text).opacity(SHARE_OPACITY[k]);
        v_flex()
            .gap_1p5()
            .child(
                h_flex().h(px(6.)).w_full().rounded(px(3.)).overflow_hidden().bg(color(p.border)).children(
                    (0..4)
                        .filter(|k| shares[*k] > 0.0)
                        .map(|k| div().h_full().w(relative((shares[k] / sum) as f32)).bg(tone(k))),
                ),
            )
            .child(h_flex().gap_4().text_xs().text_color(color(p.muted)).children((0..4).map(|k| {
                let pct = if sum > 0.0 { shares[k] / sum * 100.0 } else { 0.0 };
                h_flex()
                    .gap_1p5()
                    .child(div().size(px(7.)).rounded(px(2.)).bg(tone(k)))
                    .child(format!("{} {pct:.0}%", SHARE_NAMES[k]))
            })))
    }

    fn models(&self, summary: &UsageSummary, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = Look::get(cx).fonts.mono.clone();
        let rows = by_model(&summary.buckets);
        v_flex().child(table_head("Model", p)).children(rows.into_iter().enumerate().map(|(i, row)| {
            let partly = row.total.unpriced_records > 0 && row.total.unpriced_records < row.total.records;
            let open = row.clone();
            table_row(
                ("model", i),
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .size(px(6.))
                            .flex_shrink_0()
                            .mt(px(7.))
                            .rounded_full()
                            .bg(color(provider_color(row.provider))),
                    )
                    .child(div().truncate().child(row.model.clone())),
                &row.total,
                partly,
                &mono,
                p,
            )
            .cursor_pointer()
            .hover(|d| d.bg(color(p.hover)))
            .on_click(move |_, window, cx| model_details(open.clone(), window, cx))
        }))
    }

    fn slots_table(&self, summary: &UsageSummary, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = Look::get(cx).fonts.mono.clone();
        let rows = by_slot(&summary.buckets, &self.slots);
        let name = if self.range == Range::Today { "Hour" } else { "Day" };
        v_flex().child(table_head(name, p)).children(rows.into_iter().map(|(i, t)| {
            let label = self.slots[i].label.clone();
            let partly = t.unpriced_records > 0 && t.unpriced_records < t.records;
            table_row(("slot", i), div().flex_1().child(label), &t, partly, &mono, p)
        }))
    }

    fn repos(&self, summary: &UsageSummary, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = Look::get(cx).fonts.mono.clone();
        let known = self.daemon.read(cx).repos.clone();
        v_flex().child(table_head("Repository", p)).children(by_repo(&summary.sessions).into_iter().enumerate().map(
            |(i, row)| {
                let name = match row.repo {
                    None => "Outside a repository".to_string(),
                    Some(id) => {
                        known.iter().find(|r| r.id == id).map_or("A removed repository".into(), |r| r.name.clone())
                    }
                };
                let sessions =
                    if row.sessions == 1 { "1 session".into() } else { format!("{} sessions", count(row.sessions)) };
                let partly = row.total.unpriced_records > 0 && row.total.unpriced_records < row.total.records;
                let first = h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(div().truncate().when(row.repo.is_none(), |d| d.text_color(color(p.muted))).child(name))
                    .child(div().flex_shrink_0().text_xs().text_color(color(p.faint)).child(sessions));
                table_row(("repo", i), first, &row.total, partly, &mono, p)
            },
        ))
    }

    fn sources(&self, summary: &UsageSummary, p: &Palette) -> impl IntoElement {
        let pricing = match summary.pricing.status {
            PricingStatus::Fresh => None,
            PricingStatus::Cached => {
                Some(("The price list could not be loaded again; the costs use an older one.".to_string(), p.muted))
            }
            PricingStatus::Unavailable => {
                Some(("No price list could be loaded: tokens only, no costs.".to_string(), p.danger))
            }
        };
        v_flex()
            .gap_1()
            .text_xs()
            .text_color(color(p.faint))
            .children(summary.sources.iter().map(|s| {
                let (state, tone) = match s.status {
                    UsageSourceStatus::Ok => {
                        (format!("{} files, {} sessions", count(s.scanned_files), count(s.sessions)), p.faint)
                    }
                    UsageSourceStatus::Missing => ("not found".to_string(), p.faint),
                    UsageSourceStatus::Partial => (
                        s.message
                            .clone()
                            .unwrap_or_else(|| format!("{} lines could not be read", count(s.malformed_records))),
                        p.danger,
                    ),
                };
                h_flex()
                    .gap_2()
                    .child(div().w(px(90.)).flex_shrink_0().child(provider_name(s.provider)))
                    .child(div().min_w_0().truncate().child(s.path.clone()))
                    .child(div().flex_shrink_0().text_color(color(tone)).child(state))
            }))
            .children(pricing.map(|(t, c)| div().text_color(color(c)).child(t)))
    }
}

fn table_head(first: &'static str, p: &Palette) -> impl IntoElement {
    h_flex()
        .h(px(26.))
        .px_2()
        .gap_3()
        .border_b_1()
        .border_color(color(p.border))
        .text_xs()
        .text_color(color(p.faint))
        .child(div().flex_1().child(first))
        .child(div().w(px(90.)).text_right().child("Tokens"))
        .child(div().w(px(80.)).text_right().child("Requests"))
        .child(div().w(px(110.)).text_right().child("Cost"))
}

fn table_row(
    id: impl Into<ElementId>,
    first: Div,
    t: &Total,
    partly_unpriced: bool,
    mono: &SharedString,
    p: &Palette,
) -> Stateful<Div> {
    let cost = if partly_unpriced { format!("{} +", t.cost_text()) } else { t.cost_text() };
    let number = |w: f32, text: String| div().w(px(w)).text_right().font_family(mono.clone()).child(text);
    h_flex()
        .id(id)
        .h(size::ROW)
        .px_2()
        .gap_3()
        .rounded(size::RADIUS)
        .text_sm()
        .child(first)
        .child(number(90., tokens_text(t.tokens.total())))
        .child(number(80., count(t.records)))
        .child(
            number(110., cost).when(t.records > 0 && t.unpriced_records == t.records, |d| d.text_color(color(p.faint))),
        )
}

/// A model's figures in detail.
fn model_details(row: ModelRow, window: &mut Window, cx: &mut App) {
    let title = row.model.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let p = Look::get(cx).palette.clone();
        let mono = Look::get(cx).fonts.mono.clone();
        let t = &row.total;
        let line = |label: &str, value: String| {
            h_flex()
                .h(px(26.))
                .child(div().flex_1().text_color(color(p.muted)).child(label.to_string()))
                .child(div().font_family(mono.clone()).child(value))
        };
        let priced = t.records > t.unpriced_records;
        let cost = |v: f64| if priced { money(v) } else { "no price".into() };
        let tk = &t.tokens;
        let body = v_flex()
            .text_sm()
            .child(line("Provider", provider_name(row.provider).into()))
            .child(line("Requests", count(t.records)))
            .when(t.unpriced_records > 0, |d| {
                d.child(line(
                    "Without a price",
                    format!("{} requests, {} tokens", count(t.unpriced_records), tokens_text(t.unpriced_tokens)),
                ))
            })
            .child(div().h_2())
            .child(line("Input", format!("{} · {}", tokens_text(tk.uncached_input), cost(t.category.input))))
            .child(line("Cache read", format!("{} · {}", tokens_text(tk.cache_read), cost(t.category.cache_read))))
            .child(line("Cache write", format!("{} · {}", tokens_text(tk.cache_write), cost(t.category.cache_write))))
            .child(line("Output", format!("{} · {}", tokens_text(tk.output), cost(t.category.output))))
            .when(tk.reasoning > 0, |d| d.child(line("of it reasoning", tokens_text(tk.reasoning))))
            .child(div().h_2())
            .child(line("Cost at API prices", t.cost_text()))
            .when(t.savings > 0.0, |d| d.child(line("Saved by the cache", money(t.savings))))
            .when(t.fast > 0.0, |d| d.child(line("In the fast tier", money(t.fast))))
            .when(t.ultrafast > 0.0, |d| d.child(line("In the ultrafast tier", money(t.ultrafast))))
            .when(t.premium > 0.0, |d| d.child(line("Added for speed", money(t.premium))));
        dialog.title(title.clone()).w(px(440.)).child(body)
    });
}

impl Render for UsageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        let header = self.header(&p, cx).into_any_element();
        let body: AnyElement = match (&self.summary, &self.error) {
            (None, Some(e)) => div().p_4().text_sm().text_color(color(p.danger)).child(e.clone()).into_any_element(),
            (None, None) => div()
                .p_4()
                .text_sm()
                .text_color(color(p.faint))
                .child("Reading the agents' transcripts …")
                .into_any_element(),
            (Some(summary), error) => {
                let summary = summary.clone();
                let all = total(&summary.buckets);
                let limits = self.daemon.read(cx).limits.clone();
                let sessions = summary.sources.iter().map(|s| s.sessions).sum();
                let section = |title: &'static str| {
                    div()
                        .pt_4()
                        .pb_1()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color(p.muted))
                        .child(title)
                };
                v_flex()
                    .id("usage")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_6()
                    .py_4()
                    .gap_4()
                    .children(error.clone().map(|e| div().text_xs().text_color(color(p.danger)).child(e)))
                    .child(self.figures(&all, sessions, &p))
                    .when(!limits.is_empty(), |d| {
                        d.child(
                            v_flex()
                                .child(section("Limits"))
                                .child(crate::limits::section(&limits, crate::issues::now(), &p)),
                        )
                    })
                    .child(div().text_xs().text_color(color(p.faint)).child(
                        "Costs are what the same tokens cost at API prices. With a subscription they are only a comparison.",
                    ))
                    .when(all.unpriced_records > 0 && all.unpriced_records < all.records, |d| {
                        d.child(div().text_xs().text_color(color(p.faint)).child(format!(
                            "{} requests of models without a known price are not in the cost (marked +).",
                            count(all.unpriced_records)
                        )))
                    })
                    .when(all.records == 0, |d| {
                        d.child(div().py_6().text_sm().text_color(color(p.faint)).child("No usage in this period."))
                    })
                    .when(all.records > 0, |d| {
                        d.child(self.chart(&summary, &p, cx))
                            .child(self.share_bar(&all, &p))
                            .child(v_flex().child(section("By model")).child(self.models(&summary, &p, cx)))
                            .when(!summary.sessions.is_empty(), |d| {
                                d.child(v_flex().child(section("By repository")).child(self.repos(&summary, &p, cx)))
                            })
                            .child(v_flex().child(section(if self.range == Range::Today { "By hour" } else { "By day" })).child(self.slots_table(&summary, &p, cx)))
                    })
                    .child(v_flex().child(section("Read from")).child(self.sources(&summary, &p)))
                    .into_any_element()
            }
        };
        v_flex().size_full().child(header).child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Measure, PricingStatus, Range, RepoId, TimeZone, Timestamp, UsageBucket, UsageProvider, UsageResolution,
        UsageSessionTotal, UsageSummary, UsageTokens, UsageWindow, by_model, by_repo, by_slot, count, money, monotone,
        nice_max, plan, series, tokens_text,
    };

    fn bucket(
        day: &str,
        hour: Option<u64>,
        provider: UsageProvider,
        model: &str,
        input: u64,
        cost: f64,
    ) -> UsageBucket {
        UsageBucket {
            day: day.into(),
            hour_start: hour,
            provider,
            model: model.into(),
            tokens: UsageTokens { uncached_input: input, output: 10, ..Default::default() },
            cost_usd: cost,
            cache_savings_usd: 0.0,
            category_cost_usd: None,
            fast_cost_usd: None,
            ultrafast_cost_usd: None,
            speed_premium_usd: None,
            records: 1,
            unpriced_records: if cost == 0.0 { 1 } else { 0 },
            unpriced_tokens: 0,
        }
    }

    fn summary(window: UsageWindow, buckets: Vec<UsageBucket>) -> UsageSummary {
        UsageSummary {
            window,
            read_at: 0,
            buckets,
            sources: Vec::new(),
            sessions: Vec::new(),
            pricing: devbench_proto::UsagePricing { status: PricingStatus::Fresh, fetched_at: None, known_models: 1 },
            scan_ms: 0,
        }
    }

    fn at(iso: &str) -> Timestamp {
        iso.parse().unwrap()
    }

    #[test]
    fn days_end_today_and_today_ends_with_this_hour() {
        let (w, slots) = plan(Range::Days(7), at("2026-11-30T10:30:00Z"), &TimeZone::UTC);
        assert_eq!((w.since_day.as_str(), w.until_day.as_str()), ("2026-11-24", "2026-11-30"));
        assert_eq!(w.resolution, UsageResolution::Day);
        assert_eq!(slots.len(), 7);
        assert_eq!(slots[0].label, "Nov 24");

        let (w, slots) = plan(Range::Today, at("2026-11-30T10:30:00Z"), &TimeZone::UTC);
        let midnight = at("2026-11-30T00:00:00Z").as_second() as u64;
        assert_eq!((w.since, w.until), (Some(midnight), Some(midnight + 11 * 3600)));
        assert_eq!(slots.len(), 24);
        assert_eq!(slots[14].label, "14:00");
    }

    #[test]
    fn lines_per_provider_and_none_for_hours_to_come() {
        let (w, slots) = plan(Range::Today, at("2026-11-30T02:10:00Z"), &TimeZone::UTC);
        let midnight = w.since.unwrap();
        let s = summary(
            w,
            vec![
                bucket("2026-11-30", Some(midnight + 3600), UsageProvider::Claude, "a", 100, 1.0),
                bucket("2026-11-30", Some(midnight + 3600), UsageProvider::Claude, "b", 50, 0.5),
                bucket("2026-11-30", Some(midnight), UsageProvider::Codex, "c", 30, 0.25),
            ],
        );
        let lines = series(&s, &slots, Measure::Cost);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].provider, UsageProvider::Claude);
        assert_eq!(&lines[0].values[..4], &[Some(0.0), Some(1.5), Some(0.0), None]);
        assert_eq!(lines[1].values[0], Some(0.25));
        let tokens = series(&s, &slots, Measure::Tokens);
        assert_eq!(tokens[0].values[1], Some(170.0));
    }

    #[test]
    fn models_by_cost_and_unpriced_is_not_free() {
        let b = vec![
            bucket("2026-11-29", None, UsageProvider::Claude, "cheap", 10, 0.1),
            bucket("2026-11-30", None, UsageProvider::Claude, "dear", 10, 2.0),
            bucket("2026-11-30", None, UsageProvider::Claude, "cheap", 10, 0.1),
            bucket("2026-11-30", None, UsageProvider::Codex, "unknown", 10, 0.0),
        ];
        let rows = by_model(&b);
        let names: Vec<&str> = rows.iter().map(|r| r.model.as_str()).collect();
        assert_eq!(names, ["dear", "cheap", "unknown"]);
        assert_eq!(rows[1].total.records, 2);
        assert_eq!(rows[2].total.cost_text(), "no price");
        assert_eq!(rows[0].total.cost_text(), "$2.00");

        let (_, slots) = plan(Range::Days(3), at("2026-11-30T12:00:00Z"), &TimeZone::UTC);
        let days = by_slot(&b, &slots);
        assert_eq!(days.iter().map(|(i, t)| (*i, t.records)).collect::<Vec<_>>(), [(2, 3), (1, 1)]);
    }

    #[test]
    fn repositories_by_cost_and_outside_last() {
        let s = |repo: Option<u64>, cost: f64, records: u64| UsageSessionTotal {
            provider: UsageProvider::Claude,
            session: String::new(),
            folder: String::new(),
            tokens: UsageTokens { uncached_input: 100, ..Default::default() },
            cost_usd: cost,
            records,
            unpriced_records: 0,
            first: 0,
            last: 0,
            repo,
            lane: None,
            devbench_session: None,
        };
        let rows = by_repo(&[s(None, 50.0, 5), s(Some(1), 1.0, 1), s(Some(2), 3.0, 2), s(Some(1), 4.0, 3)]);
        let order: Vec<(Option<RepoId>, u64)> = rows.iter().map(|r| (r.repo, r.sessions)).collect();
        assert_eq!(order, [(Some(1), 2), (Some(2), 1), (None, 1)]);
        assert_eq!(rows[0].total.records, 4);
        assert_eq!(rows[0].total.tokens.total(), 200);
        assert_eq!(rows[0].total.cost_text(), "$5.00");
        assert!(by_repo(&[]).is_empty());
    }

    #[test]
    fn numbers_read_well() {
        assert_eq!(money(0.004), "<$0.01");
        assert_eq!(money(0.0), "$0.00");
        assert_eq!(money(12.345), "$12.35");
        assert_eq!(money(12_345.6), "$12,346");
        assert_eq!(count(1_234_567), "1,234,567");
        assert_eq!(tokens_text(999), "999");
        assert_eq!(tokens_text(1_500), "1.5k");
        assert_eq!(tokens_text(830_000), "830k");
        assert_eq!(tokens_text(2_000_000), "2M");
        assert_eq!(tokens_text(12_340_000), "12.3M");
        assert_eq!(nice_max(0.0), 1.0);
        assert_eq!(nice_max(3.2), 5.0);
        assert_eq!(nice_max(120.0), 200.0);
        assert_eq!(nice_max(1000.0), 1000.0);
    }

    #[test]
    fn the_curve_stays_between_its_points() {
        let pts = [(0.0, 100.0), (10.0, 100.0), (20.0, 0.0), (30.0, 100.0), (40.0, 100.0)];
        let segs = monotone(&pts);
        assert_eq!(segs.len(), 4);
        for (k, [a, b, to]) in segs.iter().enumerate() {
            let (lo, hi) = (pts[k].1.min(to.1), pts[k].1.max(to.1));
            assert!(a.1 >= lo && a.1 <= hi && b.1 >= lo && b.1 <= hi, "segment {k}: {a:?} {b:?}");
        }
        assert!(monotone(&pts[..1]).is_empty());
    }
}
