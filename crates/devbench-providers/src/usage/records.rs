//! Reads token usage out of the transcripts Claude Code and Codex keep of their sessions, one line
//! at a time, with the rules that decide what counts once.

use devbench_proto::{UsageProvider, UsageTokens};
use serde_json::{Map, Value};

use super::val;
use crate::time::parse_ms;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UsageSpeed {
    #[default]
    Standard,
    Fast,
    Ultrafast,
}

/// One billed request.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageRecord {
    pub provider: UsageProvider,
    pub timestamp_ms: i64,
    pub model: String,
    pub session_id: String,
    /// The folder the session ran in, as the agent wrote it.
    pub folder: String,
    pub totals: UsageTokens,
    /// The part of `totals.cache_creation_tokens` written with a 1-hour TTL.
    pub cache_creation_1h_tokens: u64,
    pub reported_cost_usd: Option<f64>,
    pub speed: UsageSpeed,
    /// Copies of one request share a key and count once; None when every record stands alone.
    pub dedupe_key: Option<String>,
}

/// The two kinds of transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranscriptFormat {
    /// `~/.claude/projects/**/*.jsonl`
    Claude,
    /// `~/.codex/sessions/**/rollout-*.jsonl`
    Codex,
}

/// What a format carries from one line to the next.
#[derive(Clone, Debug)]
pub enum ScanState {
    Claude,
    Codex(Box<CodexScanState>),
}

impl TranscriptFormat {
    pub fn provider(self) -> UsageProvider {
        match self {
            TranscriptFormat::Claude => UsageProvider::Claude,
            TranscriptFormat::Codex => UsageProvider::Codex,
        }
    }

    /// A line without any of these cannot matter and is not parsed.
    pub fn markers(self) -> &'static [&'static str] {
        match self {
            TranscriptFormat::Claude => &["\"usage\""],
            // metadata lines carry model, tier and session even without usage
            TranscriptFormat::Codex => &[
                "\"token_count\"",
                "\"token_usage_record\"",
                "\"turn_context\"",
                "\"thread_settings_applied\"",
                "\"session_meta\"",
            ],
        }
    }

    pub fn initial_state(self) -> ScanState {
        match self {
            TranscriptFormat::Claude => ScanState::Claude,
            TranscriptFormat::Codex => ScanState::Codex(Box::default()),
        }
    }

    pub fn parse_line(self, line: &str, state: &mut ScanState) -> Vec<UsageRecord> {
        match state {
            ScanState::Claude => parse_claude_line(line),
            ScanState::Codex(state) => parse_codex_line(line, state),
        }
    }

    pub fn malformed_records(self, state: &ScanState) -> u64 {
        match state {
            ScanState::Claude => 0,
            ScanState::Codex(state) => state.malformed_records,
        }
    }

    /// A session can lie in more than one file, so its records are matched across files: a Codex
    /// rollout that moved after it was read leaves a copy in both places.
    pub fn shared_sessions_across_files(self) -> bool {
        self == TranscriptFormat::Codex
    }
}

fn token_count(value: Option<&Value>) -> u64 {
    match val::number(value) {
        Some(number) if number > 0.0 => number.trunc() as u64,
        _ => 0,
    }
}

fn timestamp_ms(value: Option<&Value>) -> Option<i64> {
    val::string(value).and_then(parse_ms)
}

fn parse_json(line: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(line) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Claude Code

/// Claude Code uses this model for local placeholders that never reached the API.
const CLAUDE_SYNTHETIC_MODEL: &str = "<synthetic>";

fn cache_creation_1h(usage: &Map<String, Value>) -> u64 {
    val::object(usage.get("cache_creation"))
        .map(|split| token_count(split.get("ephemeral_1h_input_tokens")))
        .unwrap_or(0)
}

fn claude_totals(usage: &Map<String, Value>) -> UsageTokens {
    UsageTokens {
        uncached_input: token_count(usage.get("input_tokens")),
        cache_read: token_count(usage.get("cache_read_input_tokens")),
        cache_write: token_count(usage.get("cache_creation_input_tokens")),
        output: token_count(usage.get("output_tokens")),
        // Anthropic folds thinking tokens into output and does not break them out.
        reasoning: 0,
    }
}

/// Claude Code repeats a message's key for each content block of the answer, and copies messages
/// into resumed and forked sessions. Each key counts once, with the largest value of every channel.
pub fn parse_claude_line(line: &str) -> Vec<UsageRecord> {
    let Some(record) = parse_json(line) else { return Vec::new() };
    if val::string(record.get("type")) != Some("assistant") {
        return Vec::new();
    }
    let Some(message) = val::object(record.get("message")) else { return Vec::new() };
    let Some(usage) = val::object(message.get("usage")) else { return Vec::new() };
    let Some(timestamp_ms) = timestamp_ms(record.get("timestamp")) else { return Vec::new() };
    let model = val::string(message.get("model")).unwrap_or("");
    if model.is_empty() || model == CLAUDE_SYNTHETIC_MODEL {
        return Vec::new();
    }

    let message_id = val::string(message.get("id"));
    let request_id = val::string(record.get("requestId"));
    let dedupe_key = match (message_id, request_id) {
        (None, None) => None,
        (message_id, request_id) => Some(format!("{}:{}", message_id.unwrap_or(""), request_id.unwrap_or(""))),
    };
    let speed = if val::string(usage.get("speed")) == Some("fast") { UsageSpeed::Fast } else { UsageSpeed::Standard };
    let executor = UsageRecord {
        provider: UsageProvider::Claude,
        timestamp_ms,
        model: model.to_string(),
        session_id: val::string(record.get("sessionId")).unwrap_or("").to_string(),
        folder: val::string(record.get("cwd")).unwrap_or("").to_string(),
        totals: claude_totals(usage),
        cache_creation_1h_tokens: cache_creation_1h(usage),
        reported_cost_usd: val::number(record.get("costUSD")),
        speed,
        dedupe_key: dedupe_key.clone(),
    };

    // The top-level usage is the executor's alone. Advisor calls run on another model at its own
    // rates and appear only in `iterations`, so each is a record of its own under that model.
    let mut records = vec![executor];
    if let Some(iterations) = usage.get("iterations").and_then(Value::as_array) {
        for (index, advisor) in iterations.iter().enumerate() {
            let Some(advisor) = advisor.as_object() else { continue };
            if val::string(advisor.get("type")) != Some("advisor_message") {
                continue;
            }
            let advisor_model = val::string(advisor.get("model")).unwrap_or("");
            if advisor_model.is_empty() || advisor_model == CLAUDE_SYNTHETIC_MODEL {
                continue;
            }
            records.push(UsageRecord {
                provider: UsageProvider::Claude,
                timestamp_ms,
                model: advisor_model.to_string(),
                session_id: records[0].session_id.clone(),
                folder: records[0].folder.clone(),
                totals: claude_totals(advisor),
                cache_creation_1h_tokens: cache_creation_1h(advisor),
                reported_cost_usd: None,
                speed,
                dedupe_key: dedupe_key.as_ref().map(|key| format!("{key}:advisor:{index}")),
            });
        }
    }
    records
}

// ---------------------------------------------------------------------------------------------
// Codex

/// Codex's own counters; `input_tokens` includes the cached part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CodexTokenUsage {
    pub input_tokens: i64,
    pub cached_input_tokens: i64,
    pub cache_write_input_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_output_tokens: i64,
    pub total_tokens: i64,
}

impl CodexTokenUsage {
    fn fields(&self) -> [i64; 6] {
        [
            self.input_tokens,
            self.cached_input_tokens,
            self.cache_write_input_tokens,
            self.output_tokens,
            self.reasoning_output_tokens,
            self.total_tokens,
        ]
    }

    /// Every field from `combine`, kept only when it is valid usage.
    fn combine(combine: impl Fn(usize) -> i64) -> Option<CodexTokenUsage> {
        valid_codex_usage(CodexTokenUsage {
            input_tokens: combine(0),
            cached_input_tokens: combine(1),
            cache_write_input_tokens: combine(2),
            output_tokens: combine(3),
            reasoning_output_tokens: combine(4),
            total_tokens: combine(5),
        })
    }

    fn requested(&self) -> i64 {
        self.input_tokens + self.output_tokens
    }
}

fn valid_codex_usage(usage: CodexTokenUsage) -> Option<CodexTokenUsage> {
    let counts = usage.fields().iter().all(|value| *value >= 0);
    (counts
        && usage.cached_input_tokens + usage.cache_write_input_tokens <= usage.input_tokens
        && usage.reasoning_output_tokens <= usage.output_tokens
        && usage.total_tokens >= usage.input_tokens + usage.output_tokens)
        .then_some(usage)
}

/// `Number.isInteger(value) && value >= 0`
fn count(value: &Value) -> Option<i64> {
    let number = value.as_f64()?;
    (number.is_finite() && number.fract() == 0.0 && (0.0..9.2e18).contains(&number)).then_some(number as i64)
}

fn read_codex_token_usage(value: Option<&Value>) -> Option<CodexTokenUsage> {
    let value = value?.as_object()?;
    let input = value.get("input_tokens").filter(|value| value.is_number())?;
    let output = value.get("output_tokens").filter(|value| value.is_number())?;
    let input = count(input)?;
    let output = count(output)?;
    // a missing field has its default; one that is there has to be a count
    let field = |name: &str, default: i64| match value.get(name) {
        None => Some(default),
        Some(value) => count(value),
    };
    valid_codex_usage(CodexTokenUsage {
        input_tokens: input,
        cached_input_tokens: field("cached_input_tokens", 0)?,
        cache_write_input_tokens: field("cache_write_input_tokens", 0)?,
        output_tokens: output,
        reasoning_output_tokens: field("reasoning_output_tokens", 0)?,
        total_tokens: field("total_tokens", input + output)?,
    })
}

/// What a request is billed as is fixed when it is read, not when a later snapshot reconciles it.
#[derive(Clone, Debug, PartialEq)]
struct CodexRequestAttribution {
    timestamp_ms: i64,
    model: String,
    speed: UsageSpeed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CodexUnreportedRequest {
    attribution: CodexRequestAttribution,
    usage: CodexTokenUsage,
}

/// Codex `token_count` events carry no model or service tier, so both are carried forward: the
/// model from the most recent `turn_context`, the tier from the most recent `thread_settings_applied`.
#[derive(Clone, Debug, Default)]
pub struct CodexScanState {
    pub model: String,
    pub speed: UsageSpeed,
    pub session_id: String,
    /// From the session's first meta line.
    pub folder: String,
    last_usage_signature: Option<CodexTokenUsage>,
    last_cumulative_usage: Option<CodexTokenUsage>,
    sequence_start_signature: Option<(i64, CodexTokenUsage)>,
    latest_cumulative_at_ms: Option<i64>,
    /// `token_usage_record` usage since the last cumulative snapshot, one entry per record.
    unreported_requests: Option<Vec<CodexUnreportedRequest>>,
    request_ledger_active: bool,
    pub malformed_records: u64,
    saw_session_meta: bool,
    suppressing_fork_copies: bool,
    fork_copy_anchor_ms: i64,
}

impl CodexScanState {
    // Every move of the baseline dates it, so an older snapshot re-emitted later is never a rewind.
    fn date_baseline(&mut self, timestamp_ms: i64) {
        self.latest_cumulative_at_ms = Some(self.latest_cumulative_at_ms.unwrap_or(timestamp_ms).max(timestamp_ms));
    }

    // A zeroed baseline rebases the counters, so the sequence start measured against it is forgotten.
    fn rebase(&mut self, cumulative: CodexTokenUsage, timestamp_ms: i64) {
        self.last_cumulative_usage = Some(cumulative);
        self.date_baseline(timestamp_ms);
        self.unreported_requests = None;
        if cumulative.requested() == 0 {
            self.sequence_start_signature = None;
        }
    }

    fn attribution(&self, timestamp_ms: i64) -> CodexRequestAttribution {
        CodexRequestAttribution { timestamp_ms, model: self.model.clone(), speed: self.speed }
    }

    // The first usage line past the copied burst ends the suppression for the rest of the rollout.
    fn is_fork_copy(&mut self, timestamp_ms: i64) -> bool {
        if !self.suppressing_fork_copies {
            return false;
        }
        if timestamp_ms - self.fork_copy_anchor_ms < FORK_COPY_MAX_GAP_MS {
            self.fork_copy_anchor_ms = timestamp_ms;
            return true;
        }
        self.suppressing_fork_copies = false;
        self.last_usage_signature = None;
        false
    }

    fn request_record(&self, usage: CodexTokenUsage, attribution: &CodexRequestAttribution) -> UsageRecord {
        UsageRecord {
            provider: UsageProvider::Codex,
            timestamp_ms: attribution.timestamp_ms,
            model: attribution.model.clone(),
            session_id: self.session_id.clone(),
            folder: self.folder.clone(),
            totals: UsageTokens {
                // Codex reports `input_tokens` including the cached part.
                uncached_input: (usage.input_tokens - usage.cached_input_tokens - usage.cache_write_input_tokens)
                    as u64,
                cache_read: usage.cached_input_tokens as u64,
                cache_write: usage.cache_write_input_tokens as u64,
                output: usage.output_tokens as u64,
                // reported inside output_tokens, kept apart for the token mix
                reasoning: usage.reasoning_output_tokens as u64,
            },
            cache_creation_1h_tokens: 0,
            reported_cost_usd: None,
            speed: attribution.speed,
            dedupe_key: None,
        }
    }
}

fn advance_codex_usage(previous: Option<CodexTokenUsage>, last: CodexTokenUsage) -> Option<CodexTokenUsage> {
    let previous = previous.map(|usage| usage.fields()).unwrap_or_default();
    let last = last.fields();
    CodexTokenUsage::combine(|index| previous[index] + last[index])
}

// An interrupted turn can end before a snapshot reports its last request. Those requests are billed
// only when the `token_usage_record`s since the previous snapshot explain the whole gap; `last` is
// the final one.
fn unreported_requests(
    previous: Option<CodexTokenUsage>,
    cumulative: CodexTokenUsage,
    last: CodexTokenUsage,
    pending: Option<&Vec<CodexUnreportedRequest>>,
) -> Option<Vec<CodexUnreportedRequest>> {
    let previous = previous?.fields();
    let pending = pending?;
    let cumulative = cumulative.fields();
    let explained = (0..6).all(|key| {
        cumulative[key] - previous[key] == pending.iter().map(|request| request.usage.fields()[key]).sum::<i64>()
    });
    if !explained {
        return None;
    }
    let (final_request, earlier) = pending.split_last()?;
    let final_fields = final_request.usage.fields();
    let last = last.fields();
    let remainder = CodexTokenUsage::combine(|key| final_fields[key] - last[key])?;
    let mut requests = earlier.to_vec();
    requests.push(CodexUnreportedRequest { attribution: final_request.attribution.clone(), usage: remainder });
    requests.retain(|request| request.usage.requested() > 0);
    Some(requests)
}

// A rewound snapshot vouches only for the request it reports, so the anonymous requests read before
// it can be neither billed nor ruled out as that request's prefix.
fn discarded_requests(pending: Option<&Vec<CodexUnreportedRequest>>, last: CodexTokenUsage) -> u64 {
    let Some(pending) = pending else { return 0 };
    let Some(final_request) = pending.last() else { return 0 };
    let reported = final_request.usage == last;
    (pending.len() - usize::from(reported)) as u64
}

/// Forks copy and restamp the parent's history in a burst (gaps of 0 to 40ms); the child's own
/// usage follows a model turn (5s and more).
const FORK_COPY_MAX_GAP_MS: i64 = 1000;

fn is_forked_session_meta(payload: &Map<String, Value>) -> bool {
    if val::string(payload.get("forked_from_id")).is_some() {
        return true;
    }
    let spawn = val::object(payload.get("source"))
        .and_then(|source| val::object(source.get("subagent")))
        .and_then(|subagent| val::object(subagent.get("thread_spawn")));
    spawn.is_some_and(|spawn| val::string(spawn.get("parent_thread_id")).is_some())
}

/// Missing, default and standard tiers bill as standard; "fast" is another name for priority.
fn codex_speed(service_tier: Option<&Value>) -> UsageSpeed {
    match val::string(service_tier) {
        Some("priority" | "fast") => UsageSpeed::Fast,
        Some("ultrafast") => UsageSpeed::Ultrafast,
        _ => UsageSpeed::Standard,
    }
}

/// Identified request-ledger entries report spending on their own; older rollouts only have context
/// snapshots, whose per-request deltas are checked against the cumulative counters.
pub fn parse_codex_line(line: &str, state: &mut CodexScanState) -> Vec<UsageRecord> {
    let Some(record) = parse_json(line) else { return Vec::new() };
    let Some(payload) = val::object(record.get("payload")) else { return Vec::new() };
    let record_type = val::string(record.get("type"));
    let payload_type = val::string(payload.get("type"));

    if record_type == Some("session_meta") {
        // Only the first meta names this session; copied ancestor metas would misattribute later records.
        if state.saw_session_meta {
            return Vec::new();
        }
        state.saw_session_meta = true;
        let id = match payload.get("id") {
            Some(id) if !id.is_null() => Some(id),
            _ => payload.get("session_id"),
        };
        if let Some(id) = val::string(id) {
            state.session_id = id.to_string();
        }
        if let Some(cwd) = val::string(payload.get("cwd")) {
            state.folder = cwd.to_string();
        }
        if let Some(meta_ms) = timestamp_ms(record.get("timestamp"))
            && is_forked_session_meta(payload)
        {
            state.suppressing_fork_copies = true;
            state.fork_copy_anchor_ms = meta_ms;
        }
        return Vec::new();
    }

    if record_type == Some("turn_context") {
        state.request_ledger_active = false;
        if let Some(model) = val::string(payload.get("model")) {
            state.model = model.to_string();
        }
        return Vec::new();
    }

    // Request ledgers include spending that context snapshots can leave out.
    if record_type == Some("token_usage_record") {
        let at = timestamp_ms(record.get("timestamp"));
        let usage = read_codex_token_usage(payload.get("usage"));
        let (Some(at), Some(usage)) = (at, usage) else { return Vec::new() };
        if state.model.is_empty() {
            return Vec::new();
        }
        // copied history is already billed in the parent
        if state.is_fork_copy(at) {
            return Vec::new();
        }
        if let Some(response_id) = val::string(payload.get("response_id")).filter(|id| !id.is_empty()) {
            let pending = state.unreported_requests.take().unwrap_or_default();
            state.request_ledger_active = true;
            for request in &pending {
                state.last_cumulative_usage = advance_codex_usage(state.last_cumulative_usage, request.usage);
            }
            state.last_cumulative_usage = advance_codex_usage(state.last_cumulative_usage, usage);
            state.date_baseline(at);
            let mut records: Vec<UsageRecord> =
                pending.iter().map(|request| state.request_record(request.usage, &request.attribution)).collect();
            let mut own = state.request_record(usage, &state.attribution(at));
            own.dedupe_key = Some(serde_json::json!(["codex", state.session_id, response_id]).to_string());
            records.push(own);
            return records;
        }
        state.request_ledger_active = false;
        let attribution = state.attribution(at);
        state.unreported_requests.get_or_insert_with(Vec::new).push(CodexUnreportedRequest { attribution, usage });
        return Vec::new();
    }

    if payload_type == Some("thread_settings_applied") {
        if let Some(settings) = val::object(payload.get("thread_settings")) {
            state.speed = codex_speed(settings.get("service_tier"));
        }
        return Vec::new();
    }

    if payload_type != Some("token_count") {
        return Vec::new();
    }
    let Some(info) = val::object(payload.get("info")) else { return Vec::new() };

    // Codex may re-emit these counters after the model or the timestamp becomes known.
    let Some(at) = timestamp_ms(record.get("timestamp")) else { return Vec::new() };
    if state.model.is_empty() {
        return Vec::new();
    }

    let last = read_codex_token_usage(info.get("last_token_usage"));
    let has_cumulative = info.get("total_token_usage").is_some_and(|value| !value.is_null());
    let cumulative = if has_cumulative { read_codex_token_usage(info.get("total_token_usage")) } else { None };

    if state.is_fork_copy(at) {
        // Copied history is already billed in the parent, but sets the child's baseline.
        if let Some(cumulative) = cumulative {
            state.rebase(cumulative, at);
        } else if let Some(last) = last
            && !has_cumulative
            && Some(last) != state.last_usage_signature
        {
            state.last_cumulative_usage = advance_codex_usage(state.last_cumulative_usage, last);
            state.date_baseline(at);
        }
        state.last_usage_signature = last;
        return Vec::new();
    }

    // Context snapshots can rewind on resume and leave out compaction spending; identified requests are authoritative.
    if state.request_ledger_active {
        if let Some(cumulative) = cumulative {
            state.rebase(cumulative, at);
        }
        return Vec::new();
    }

    let previous = state.last_cumulative_usage;
    let latest_cumulative_at_ms = state.latest_cumulative_at_ms;
    let pending = state.unreported_requests.clone();
    // A valid snapshot stays the next baseline even when its paired request is malformed.
    if let Some(cumulative) = cumulative {
        state.rebase(cumulative, at);
    }
    let Some(last) = last else {
        state.malformed_records += 1;
        return Vec::new();
    };
    if has_cumulative && cumulative.is_none() {
        state.malformed_records += 1;
        return Vec::new();
    }

    // Counters without input and output report the context size, not a request.
    if last.requested() == 0 {
        state.last_usage_signature = None;
        return Vec::new();
    }

    if cumulative.is_some() && cumulative == previous {
        return Vec::new();
    }

    if last.total_tokens != last.requested() {
        state.malformed_records += 1;
        return Vec::new();
    }

    let mut unreported = Vec::new();
    if let Some(cumulative) = cumulative {
        let cumulative_fields = cumulative.fields();
        let last_fields = last.fields();
        // A session resumed in a new Codex process restarts its cumulative counters at this request.
        let restarted = cumulative == last;
        let sequence_start = (at, last);
        // Only the same event is a replay; a later request can restart with the same counters.
        if restarted && Some(sequence_start) == state.sequence_start_signature {
            state.last_cumulative_usage = previous;
            // The kept baseline keeps its own age; one of unknown age must not take the replay's.
            if latest_cumulative_at_ms.is_none() {
                state.latest_cumulative_at_ms = None;
            }
            return Vec::new();
        }
        // Forks and paginated continuations can inherit totals without copying a counter snapshot,
        // and a later request can continue from an earlier snapshot; a re-emitted old snapshot is
        // not later. Only the latest request is billed, and the unseen prefix has to be valid usage too.
        let lowered = previous.is_some_and(|previous| {
            let previous = previous.fields();
            (0..6).any(|key| cumulative_fields[key] < previous[key])
        });
        let rewound = lowered && latest_cumulative_at_ms.is_some_and(|latest| at > latest);
        let reconciled = match previous {
            Some(previous) if !rewound => {
                let previous = previous.fields();
                (0..6).all(|key| cumulative_fields[key] - previous[key] == last_fields[key])
            }
            _ => CodexTokenUsage::combine(|key| cumulative_fields[key] - last_fields[key]).is_some(),
        };
        if !restarted && !reconciled {
            match unreported_requests(previous, cumulative, last, pending.as_ref()) {
                None => {
                    // A rejected snapshot from before the baseline's time is a replay, not the next
                    // baseline. At the baseline's own time only lower counters are one; zeroed
                    // counters still rebase.
                    let replayed = latest_cumulative_at_ms
                        .is_some_and(|latest| at < latest || (at == latest && lowered && cumulative.requested() > 0));
                    if replayed {
                        state.last_cumulative_usage = previous;
                        if pending.is_some() {
                            state.unreported_requests = pending;
                        }
                    }
                    state.malformed_records += 1;
                    return Vec::new();
                }
                Some(bridged) => unreported = bridged,
            }
        } else if !restarted && rewound {
            state.malformed_records += discarded_requests(pending.as_ref(), last);
        }
        if restarted {
            state.sequence_start_signature = Some(sequence_start);
        }
    } else {
        if Some(last) == state.last_usage_signature {
            return Vec::new();
        }
        // Expected totals advance for billed legacy requests, so a cumulative re-emission is stale.
        let Some(advanced) = advance_codex_usage(previous, last) else {
            state.malformed_records += 1;
            return Vec::new();
        };
        state.last_cumulative_usage = Some(advanced);
        state.date_baseline(at);
    }
    state.last_usage_signature = Some(last);

    let mut records: Vec<UsageRecord> =
        unreported.iter().map(|request| state.request_record(request.usage, &request.attribution)).collect();
    records.push(state.request_record(last, &state.attribution(at)));
    records
}
