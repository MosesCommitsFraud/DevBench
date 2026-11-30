//! Usage: the tokens Claude Code and Codex used on a host, what that would cost at API prices,
//! summed by day (or hour), provider and model. devbenchd reads the agents' own transcripts on its
//! host, all sessions there, not only DevBench's; the app shows the result.

use serde::{Deserialize, Serialize};

use crate::{LaneId, RepoId, SessionId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageProvider {
    Claude,
    Codex,
}

impl UsageProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            UsageProvider::Claude => "claude",
            UsageProvider::Codex => "codex",
        }
    }
}

/// Input is uncached + cache reads + cache writes; reasoning is already part of output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct UsageTokens {
    pub uncached_input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub reasoning: u64,
}

impl UsageTokens {
    /// Everything billed: input of all kinds and output.
    pub fn total(&self) -> u64 {
        self.uncached_input + self.cache_read + self.cache_write + self.output
    }
}

/// Cost split by kind of token, in US dollars.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageCategoryCost {
    pub input: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub output: f64,
}

/// One provider's use of one model in one day, or in one hour of an hourly window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageBucket {
    /// YYYY-MM-DD in the window's time zone.
    pub day: String,
    /// Start of the hour, seconds since 1970 (UTC); only in an hourly window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hour_start: Option<u64>,
    pub provider: UsageProvider,
    pub model: String,
    pub tokens: UsageTokens,
    /// At API prices; records without a known price add nothing here (see `unpriced_records`).
    pub cost_usd: f64,
    /// What the cache reads cost less than plain input would have.
    pub cache_savings_usd: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category_cost_usd: Option<UsageCategoryCost>,
    /// The cost of requests in a faster tier, and what that tier added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ultrafast_cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_premium_usd: Option<f64>,
    /// Requests counted.
    pub records: u64,
    /// Requests of a model no price is known for: their cost is unknown, not zero.
    pub unpriced_records: u64,
    pub unpriced_tokens: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageSourceStatus {
    Ok,
    /// The folder is not there: the agent is not used on this host, or keeps its files elsewhere.
    Missing,
    /// Some files or lines could not be read; `message` says which.
    Partial,
}

/// One folder of transcripts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageSource {
    pub provider: UsageProvider,
    /// The folder on the host.
    pub path: String,
    pub status: UsageSourceStatus,
    pub scanned_files: u64,
    pub skipped_files: u64,
    pub malformed_records: u64,
    /// Distinct sessions with usage in the window; buckets cannot be summed for this.
    pub sessions: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PricingStatus {
    /// The price table is less than a day old.
    Fresh,
    /// An older table, because a new one could not be fetched.
    Cached,
    /// No table: there are tokens but no cost.
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsagePricing {
    pub status: PricingStatus,
    /// Seconds since 1970 (UTC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<u64>,
    pub known_models: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageResolution {
    #[default]
    Day,
    Hour,
}

/// The days (or hours) asked for.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct UsageWindow {
    /// YYYY-MM-DD, both included.
    pub since_day: String,
    pub until_day: String,
    /// IANA zone the days are counted in, like `Europe/Berlin`; empty for the host's own zone.
    /// An unknown zone counts in UTC.
    #[serde(default)]
    pub time_zone: String,
    #[serde(default)]
    pub resolution: UsageResolution,
    /// Exact bounds in seconds since 1970 (UTC), at most 48 hours apart; needed for hours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageSummary {
    /// The window as counted: the zone filled in.
    pub window: UsageWindow,
    /// Seconds since 1970 (UTC).
    pub read_at: u64,
    /// By day (and hour), provider and model.
    pub buckets: Vec<UsageBucket>,
    /// By agent session, all models together, the most expensive first: for usage by repo and
    /// by session.
    #[serde(default)]
    pub sessions: Vec<UsageSessionTotal>,
    pub sources: Vec<UsageSource>,
    pub pricing: UsagePricing,
    /// How long reading took; a second read of unchanged files is quick.
    pub scan_ms: u64,
}

/// One agent session's use in the window, all its models together.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageSessionTotal {
    pub provider: UsageProvider,
    /// The agent's own session id; empty when its transcript names none.
    pub session: String,
    /// The folder it ran in, as the agent wrote it (the first one, if it moved).
    pub folder: String,
    pub tokens: UsageTokens,
    pub cost_usd: f64,
    pub records: u64,
    pub unpriced_records: u64,
    /// Seconds since 1970 (UTC) of its first and last request in the window.
    pub first: u64,
    pub last: u64,
    /// The repository the folder belongs to (its checkout or one of its lanes), as devbenchd knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<RepoId>,
    /// The lane whose folder it is, while the lane is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<LaneId>,
    /// The DevBench session that ran it, when DevBench started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devbench_session: Option<SessionId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    /// The 5-hour window.
    Session,
    Weekly,
    Monthly,
    Other,
}

/// One allowance of a subscription: the 5-hour session, the week, a month.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LimitWindow {
    /// As the provider names it: `five_hour`, `seven_day`, `primary`.
    pub id: String,
    pub kind: LimitKind,
    /// For people: "Session", "Weekly".
    pub label: String,
    /// 0 to 100.
    pub used_percent: f64,
    /// Seconds since 1970 (UTC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
    /// How long the window is, for the pace: used against time gone by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_mins: Option<u64>,
}

/// How much of a provider's subscription limits is used, as the provider reports it itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProviderLimits {
    pub provider: UsageProvider,
    /// When the provider said it, seconds since 1970 (UTC); none when it never did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<u64>,
    /// The subscription, as the provider names it: "max", "plus", "free".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    pub windows: Vec<LimitWindow>,
    /// Why there are no windows, for people: not signed in, an API key (no plan limits), no
    /// source yet. Never an estimate instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}
