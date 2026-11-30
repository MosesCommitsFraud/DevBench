//! Usage of a time window: every request the two programs wrote down, counted once, priced, and
//! summed by day (or hour), provider and model.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use devbench_proto::{
    UsageBucket, UsageCategoryCost, UsageProvider, UsageResolution, UsageSessionTotal, UsageSource, UsageSourceStatus,
    UsageSummary, UsageTokens, UsageWindow,
};
use jiff::tz::TimeZone;

use super::pricing::{CostSource, ModelRate, RateProvider, RateSource, RateTable, cache_savings_usd, price_usage};
use super::records::{TranscriptFormat, UsageRecord, UsageSpeed};
use super::scan::{CachedFile, TranscriptCache, TranscriptFile, list_transcript_files, read_changed};
use crate::time::{now_ms, parse_ms, secs};

const HOUR_MS: i64 = 60 * 60 * 1000;
const QUARTER_HOUR_MS: i64 = 15 * 60 * 1000;
const READ_CONCURRENCY: usize = 4;

/// One folder of transcripts and how to read them.
#[derive(Clone, Debug)]
pub struct TranscriptDirectory {
    pub format: TranscriptFormat,
    pub dir: PathBuf,
}

/// `home/sub`, absolute, with `.` and `..` taken out.
fn resolve(home: &Path, sub: &str) -> PathBuf {
    let joined = home.join(sub);
    let joined = if joined.is_absolute() { joined } else { std::env::current_dir().unwrap_or_default().join(joined) };
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Where the programs keep their transcripts: their own folder in `home`, or the one their
/// variable names.
pub fn transcript_directories(home: &Path, env: impl Fn(&str) -> Option<String>) -> Vec<TranscriptDirectory> {
    let mut claude_homes: Vec<PathBuf> = Vec::new();
    if let Some(home) = env("CLAUDE_CONFIG_DIR").map(|home| home.trim().to_string()).filter(|home| !home.is_empty()) {
        claude_homes.push(PathBuf::from(home));
    }
    claude_homes.push(home.join(".claude"));
    let codex_home = env("CODEX_HOME")
        .map(|home| home.trim().to_string())
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let mut directories = Vec::new();
    // sessions started without the variable lie in the default folder either way
    for home in claude_homes {
        let dir = resolve(&home, "projects");
        if !directories.iter().any(|known: &TranscriptDirectory| known.dir == dir) {
            directories.push(TranscriptDirectory { format: TranscriptFormat::Claude, dir });
        }
    }
    directories.push(TranscriptDirectory { format: TranscriptFormat::Codex, dir: resolve(&codex_home, "sessions") });
    directories
}

fn is_day(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| if index == 4 || index == 7 { *byte == b'-' } else { byte.is_ascii_digit() })
}

/// The window as it is counted: days checked, the zone filled in (the host's own when none is
/// named, UTC when the name is unknown), hours only with their bounds. The error is a sentence
/// for the user.
pub fn check_window(window: &UsageWindow) -> Result<UsageWindow, String> {
    let (since_day, until_day) = (window.since_day.trim(), window.until_day.trim());
    if !is_day(since_day) || !is_day(until_day) || since_day > until_day {
        return Err("Usage needs its first and last day as YYYY-MM-DD, the first not after the last.".into());
    }
    let named = window.time_zone.trim();
    let time_zone = if named.is_empty() {
        TimeZone::system().iana_name().unwrap_or("UTC").to_string()
    } else if zone(named).is_some() {
        named.to_string()
    } else {
        "UTC".into()
    };
    let checked = UsageWindow {
        since_day: since_day.to_string(),
        until_day: until_day.to_string(),
        time_zone,
        resolution: UsageResolution::Day,
        since: None,
        until: None,
    };
    if window.resolution == UsageResolution::Day {
        return Ok(checked);
    }
    match (window.since, window.until) {
        (Some(since), Some(until)) if until > since && until - since <= 48 * 3600 => {
            Ok(UsageWindow { resolution: UsageResolution::Hour, since: Some(since), until: Some(until), ..checked })
        }
        _ => Err("Usage by the hour needs its start and end, at most 48 hours apart.".into()),
    }
}

fn zone(name: &str) -> Option<TimeZone> {
    if name.eq_ignore_ascii_case("UTC") {
        return Some(TimeZone::UTC);
    }
    jiff::tz::db().get(name).ok()
}

/// The day of a time in the window's zone. Quarter-hour slots are kept to spare a zone lookup per
/// record; a slot midnight falls into is worked out exactly.
struct DayFormatter {
    zone: TimeZone,
    days: HashMap<i64, Option<String>>,
}

impl DayFormatter {
    fn new(zone: TimeZone) -> DayFormatter {
        DayFormatter { zone, days: HashMap::new() }
    }

    fn format(&self, ms: i64) -> String {
        let at = jiff::Timestamp::from_millisecond(ms).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
        let date = at.to_zoned(self.zone.clone()).date();
        format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
    }

    fn day(&mut self, ms: i64) -> String {
        let slot = ms.div_euclid(QUARTER_HOUR_MS);
        if !self.days.contains_key(&slot) {
            let first = self.format(slot * QUARTER_HOUR_MS);
            let last = self.format((slot + 1) * QUARTER_HOUR_MS - 1);
            self.days.insert(slot, (first == last).then_some(first));
        }
        match &self.days[&slot] {
            Some(day) => day.clone(),
            None => self.format(ms),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct MutableBucket {
    totals: UsageTokens,
    cost_usd: f64,
    cache_savings_usd: f64,
    category_cost_usd: Option<UsageCategoryCost>,
    fast_cost_usd: f64,
    ultrafast_cost_usd: f64,
    speed_premium_usd: f64,
    records: u64,
    unpriced_records: u64,
    unpriced_tokens: u64,
}

/// Partial copies share a billed message's key: each token channel keeps its largest value and the
/// larger reported cost; time, model, session and speed stay the first copy's, so it stays in its bucket.
pub fn merge_usage_copies(held: &UsageRecord, copy: &UsageRecord) -> UsageRecord {
    let (a, b) = (&held.totals, &copy.totals);
    let reported_cost_usd = match (held.reported_cost_usd, copy.reported_cost_usd) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    UsageRecord {
        cache_creation_1h_tokens: held.cache_creation_1h_tokens.max(copy.cache_creation_1h_tokens),
        totals: UsageTokens {
            uncached_input: a.uncached_input.max(b.uncached_input),
            cache_read: a.cache_read.max(b.cache_read),
            cache_write: a.cache_write.max(b.cache_write),
            output: a.output.max(b.output),
            reasoning: a.reasoning.max(b.reasoning),
        },
        reported_cost_usd,
        ..held.clone()
    }
}

fn add_tokens(sum: &mut UsageTokens, add: &UsageTokens) {
    sum.uncached_input += add.uncached_input;
    sum.cache_read += add.cache_read;
    sum.cache_write += add.cache_write;
    sum.output += add.output;
    sum.reasoning += add.reasoning;
}

fn round_usd(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

type BucketKey = (String, Option<i64>, UsageProvider, String);

/// Counts each request once across the whole scan: Claude Code copies records into resumed and
/// forked transcripts.
pub struct UsageAggregator {
    window: UsageWindow,
    table: Arc<RateTable>,
    rates: HashMap<String, Option<Arc<ModelRate>>>,
    keys: HashMap<BucketKey, usize>,
    buckets: Vec<(BucketKey, MutableBucket)>,
    /// By key: the request as merged so far, and its bucket (None when its first copy fell outside the window).
    seen_index: HashMap<String, usize>,
    seen: Vec<(UsageRecord, Option<usize>)>,
    days: DayFormatter,
    hourly: Option<(i64, i64)>,
    /// By provider and agent session.
    sessions: HashMap<(UsageProvider, String), UsageSessionTotal>,
}

impl UsageAggregator {
    pub fn new(window: UsageWindow, table: Arc<RateTable>) -> UsageAggregator {
        let days = DayFormatter::new(zone(&window.time_zone).unwrap_or(TimeZone::UTC));
        let hourly = match (window.resolution, window.since, window.until) {
            (UsageResolution::Hour, Some(since), Some(until)) => Some((since as i64 * 1000, until as i64 * 1000)),
            _ => None,
        };
        UsageAggregator {
            window,
            table,
            rates: HashMap::new(),
            keys: HashMap::new(),
            buckets: Vec::new(),
            seen_index: HashMap::new(),
            seen: Vec::new(),
            days,
            hourly,
            sessions: HashMap::new(),
        }
    }

    /// True when the record lies in the window and was not seen before.
    pub fn add(&mut self, record: UsageRecord) -> bool {
        if let Some(key) = &record.dedupe_key
            && let Some(&index) = self.seen_index.get(key)
        {
            let (held, bucket) = &mut self.seen[index];
            if bucket.is_some() {
                *held = merge_usage_copies(held, &record);
            }
            return false;
        }
        let bucket = self.place(&record);
        if let Some(key) = &record.dedupe_key {
            self.seen_index.insert(key.clone(), self.seen.len());
            self.seen.push((record.clone(), bucket));
        }
        let Some(bucket) = bucket else { return false };
        // keyed usage is counted in finish(), once all its copies are merged
        if record.dedupe_key.is_none() {
            self.accumulate(bucket, &record);
        }
        true
    }

    fn place(&mut self, record: &UsageRecord) -> Option<usize> {
        if let Some((since, until)) = self.hourly
            && (record.timestamp_ms < since || record.timestamp_ms >= until)
        {
            return None;
        }
        let day = self.days.day(record.timestamp_ms);
        if self.hourly.is_none() && (day < self.window.since_day || day > self.window.until_day) {
            return None;
        }
        let hour_start =
            self.hourly.map(|(since, _)| since + (record.timestamp_ms - since).div_euclid(HOUR_MS) * HOUR_MS);
        let key = (day, hour_start, record.provider, record.model.clone());
        if let Some(&index) = self.keys.get(&key) {
            return Some(index);
        }
        self.keys.insert(key.clone(), self.buckets.len());
        self.buckets.push((key, MutableBucket::default()));
        Some(self.buckets.len() - 1)
    }

    fn rate(&mut self, model: &str) -> Option<Arc<ModelRate>> {
        if let Some(rate) = self.rates.get(model) {
            return rate.clone();
        }
        let rate = self.table.lookup(model);
        self.rates.insert(model.to_string(), rate.clone());
        rate
    }

    fn accumulate(&mut self, index: usize, record: &UsageRecord) {
        let rate = self.rate(&record.model);
        let priced = price_usage(rate.as_deref(), record);
        let savings = cache_savings_usd(rate.as_deref(), record);
        let session =
            self.sessions.entry((record.provider, record.session_id.clone())).or_insert_with(|| UsageSessionTotal {
                provider: record.provider,
                session: record.session_id.clone(),
                folder: record.folder.clone(),
                tokens: UsageTokens::default(),
                cost_usd: 0.0,
                records: 0,
                unpriced_records: 0,
                first: secs(record.timestamp_ms),
                last: secs(record.timestamp_ms),
                repo: None,
                lane: None,
                devbench_session: None,
            });
        add_tokens(&mut session.tokens, &record.totals);
        session.cost_usd += priced.cost_usd;
        session.records += 1;
        session.unpriced_records += u64::from(priced.cost_source == CostSource::Unpriced);
        session.first = session.first.min(secs(record.timestamp_ms));
        session.last = session.last.max(secs(record.timestamp_ms));
        if session.folder.is_empty() {
            session.folder = record.folder.clone();
        }
        let bucket = &mut self.buckets[index].1;
        let totals = &mut bucket.totals;
        totals.uncached_input += record.totals.uncached_input;
        totals.cache_read += record.totals.cache_read;
        totals.cache_write += record.totals.cache_write;
        totals.output += record.totals.output;
        totals.reasoning += record.totals.reasoning;
        bucket.cost_usd += priced.cost_usd;
        if let Some(add) = priced.category_cost_usd {
            bucket.category_cost_usd = Some(match bucket.category_cost_usd {
                None => add,
                Some(sum) => UsageCategoryCost {
                    input: sum.input + add.input,
                    cache_read: sum.cache_read + add.cache_read,
                    cache_write: sum.cache_write + add.cache_write,
                    output: sum.output + add.output,
                },
            });
        }
        match record.speed {
            UsageSpeed::Fast => bucket.fast_cost_usd += priced.cost_usd,
            UsageSpeed::Ultrafast => bucket.ultrafast_cost_usd += priced.cost_usd,
            UsageSpeed::Standard => {}
        }
        bucket.speed_premium_usd += priced.speed_premium_usd;
        bucket.cache_savings_usd += savings;
        bucket.records += 1;
        if priced.cost_source == CostSource::Unpriced {
            bucket.unpriced_records += 1;
            bucket.unpriced_tokens += record.totals.uncached_input
                + record.totals.cache_read
                + record.totals.cache_write
                + record.totals.output;
        }
    }

    /// The buckets by day (or hour), provider and model, and the totals by agent session.
    pub fn finish(mut self) -> (Vec<UsageBucket>, Vec<UsageSessionTotal>) {
        for (record, bucket) in std::mem::take(&mut self.seen) {
            if let Some(bucket) = bucket {
                self.accumulate(bucket, &record);
            }
        }
        let nonzero = |value: f64| Some(round_usd(value)).filter(|value| *value != 0.0);
        let mut buckets: Vec<UsageBucket> = self
            .buckets
            .into_iter()
            .filter(|(_, bucket)| bucket.records > 0)
            .map(|((day, hour_start, provider, model), bucket)| UsageBucket {
                day,
                hour_start: hour_start.map(secs),
                provider,
                model,
                tokens: bucket.totals,
                cost_usd: bucket.cost_usd,
                cache_savings_usd: bucket.cache_savings_usd,
                category_cost_usd: bucket.category_cost_usd.map(|category| UsageCategoryCost {
                    input: round_usd(category.input),
                    cache_read: round_usd(category.cache_read),
                    cache_write: round_usd(category.cache_write),
                    output: round_usd(category.output),
                }),
                fast_cost_usd: nonzero(bucket.fast_cost_usd),
                ultrafast_cost_usd: nonzero(bucket.ultrafast_cost_usd),
                speed_premium_usd: nonzero(bucket.speed_premium_usd),
                records: bucket.records,
                unpriced_records: bucket.unpriced_records,
                unpriced_tokens: bucket.unpriced_tokens,
            })
            .collect();
        buckets.sort_by(|a, b| {
            a.day
                .cmp(&b.day)
                .then_with(|| a.hour_start.cmp(&b.hour_start))
                .then_with(|| a.provider.as_str().cmp(b.provider.as_str()))
                .then_with(|| a.model.cmp(&b.model))
        });
        let mut sessions: Vec<UsageSessionTotal> = self
            .sessions
            .into_values()
            .map(|session| UsageSessionTotal { cost_usd: round_usd(session.cost_usd), ..session })
            .collect();
        sessions.sort_by(|a, b| {
            b.cost_usd
                .total_cmp(&a.cost_usd)
                .then_with(|| b.tokens.total().cmp(&a.tokens.total()))
                .then_with(|| a.session.cmp(&b.session))
        });
        (buckets, sessions)
    }
}

/// One file as the scan read it.
struct ScannedFile {
    format: TranscriptFormat,
    parsed: Option<Arc<CachedFile>>,
}

// Only sessions that lie in more than one file need matching across files.
fn shared_sessions(files: &[&ScannedFile]) -> HashSet<String> {
    let mut first_file: HashMap<&str, usize> = HashMap::new();
    let mut shared = HashSet::new();
    for (index, file) in files.iter().enumerate() {
        let Some(parsed) = &file.parsed else { continue };
        if !file.format.shared_sessions_across_files() {
            continue;
        }
        let mut previous = "";
        for record in &parsed.parsed.records {
            let session = record.session_id.as_str();
            if session == previous || session.is_empty() {
                continue;
            }
            previous = session;
            match first_file.get(session) {
                None => {
                    first_file.insert(session, index);
                }
                Some(&first) if first != index => {
                    shared.insert(session.to_string());
                }
                Some(_) => {}
            }
        }
    }
    shared
}

type Directories = Box<dyn Fn() -> Vec<TranscriptDirectory> + Send + Sync>;

/// The usage page's data. One scan runs at a time: scans share the file cache, and two would read
/// the same files twice; a caller that asks meanwhile waits and then reads from the cache.
pub struct UsageService {
    cache: Mutex<TranscriptCache>,
    rates: Box<dyn RateProvider>,
    directories: Directories,
}

impl UsageService {
    /// Prices kept in `rates_file`, transcripts where Claude Code and Codex keep them for the
    /// user whose home folder is `home`.
    pub fn new(rates_file: PathBuf, home: PathBuf) -> UsageService {
        UsageService::with(
            Box::new(RateSource::new(rates_file)),
            Box::new(move || transcript_directories(&home, |name| std::env::var(name).ok())),
        )
    }

    pub fn with(rates: Box<dyn RateProvider>, directories: Directories) -> UsageService {
        UsageService { cache: Mutex::new(TranscriptCache::default()), rates, directories }
    }

    /// The usage of a window (see [`check_window`]). Blocks while it reads; devbenchd calls it off
    /// its async threads.
    pub fn summary(&self, window: &UsageWindow) -> Result<UsageSummary, String> {
        let window = &check_window(window)?;
        let mut cache = self.cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let started = Instant::now();
        let rates = self.rates.get();
        // a file last written before the window began holds nothing from it; half a day covers any time zone
        let since_ms = match (window.resolution, window.since) {
            (UsageResolution::Hour, Some(since)) => since as i64 * 1000,
            _ => parse_ms(&format!("{}T00:00:00Z", window.since_day)).unwrap_or(0) - 14 * HOUR_MS,
        };

        struct Folder {
            format: TranscriptFormat,
            dir: PathBuf,
            listing: Option<u64>,
            files: Vec<ScannedFile>,
        }
        let mut folders: Vec<Folder> = Vec::new();
        for TranscriptDirectory { format, dir } in (self.directories)() {
            let listing = list_transcript_files(&dir, since_ms);
            let failed = listing.as_ref().map(|(_, failed)| *failed);
            let files = listing.map(|(files, _)| files).unwrap_or_default();
            let files = read_files(&mut cache, &files, format);
            folders.push(Folder { format, dir, listing: failed, files });
        }

        let all: Vec<&ScannedFile> = folders.iter().flat_map(|folder| folder.files.iter()).collect();
        let cross_file_sessions = shared_sessions(&all);
        let mut aggregator = UsageAggregator::new(window.clone(), rates.table.clone());
        let mut sources = Vec::new();
        for folder in &folders {
            let (mut scanned_files, mut skipped_files, mut malformed_records) = (0u64, 0u64, 0u64);
            let mut session_ids: HashSet<&str> = HashSet::new();
            for file in &folder.files {
                let Some(cached) = &file.parsed else {
                    skipped_files += 1;
                    continue;
                };
                scanned_files += 1;
                malformed_records += cached.parsed.malformed_records;
                // a request of a shared session is the same one in both files: same time, model and counts, in the same order
                let mut occurrences: HashMap<String, u64> = HashMap::new();
                for record in cached.parsed.records.iter().chain(&cached.parsed.tail_records) {
                    let mut counted = record.clone();
                    if record.dedupe_key.is_none() && cross_file_sessions.contains(&record.session_id) {
                        let t = &record.totals;
                        let key = format!(
                            "{}\u{0}{}\u{0}{}\u{0}{}\u{0}{},{},{},{},{}",
                            record.provider.as_str(),
                            record.session_id,
                            record.timestamp_ms,
                            record.model,
                            t.uncached_input,
                            t.cache_read,
                            t.cache_write,
                            t.output,
                            t.reasoning
                        );
                        let occurrence = occurrences.entry(key.clone()).or_insert(0);
                        *occurrence += 1;
                        counted.dedupe_key = Some(format!("{key}:{occurrence}"));
                    }
                    if aggregator.add(counted) && !record.session_id.is_empty() {
                        session_ids.insert(&record.session_id);
                    }
                }
            }
            let failed = skipped_files + folder.listing.unwrap_or(0);
            let dir = folder.dir.to_string_lossy().into_owned();
            let mut messages = Vec::new();
            if failed > 0 {
                messages.push(format!(
                    "{failed} transcript file(s) or folder(s) in {dir} could not be read; usage may be incomplete."
                ));
            }
            if malformed_records > 0 {
                messages.push(format!("{malformed_records} malformed or inconsistent usage record(s) were skipped; usage may be incomplete."));
            }
            sources.push(UsageSource {
                provider: folder.format.provider(),
                path: dir,
                status: if folder.listing.is_none() {
                    UsageSourceStatus::Missing
                } else if messages.is_empty() {
                    UsageSourceStatus::Ok
                } else {
                    UsageSourceStatus::Partial
                },
                scanned_files,
                skipped_files,
                malformed_records,
                sessions: session_ids.len() as u64,
                message: (!messages.is_empty()).then(|| messages.join(" ")),
            });
        }

        let (buckets, sessions) = aggregator.finish();
        Ok(UsageSummary {
            window: window.clone(),
            read_at: secs(now_ms()),
            buckets,
            sessions,
            sources,
            pricing: rates.pricing,
            scan_ms: started.elapsed().as_millis() as u64,
        })
    }
}

/// Reads the files of one folder: unchanged ones from the cache, the others four at a time.
fn read_files(cache: &mut TranscriptCache, files: &[TranscriptFile], format: TranscriptFormat) -> Vec<ScannedFile> {
    let mut results: Vec<Option<Arc<CachedFile>>> = files.iter().map(|file| cache.unchanged(file)).collect();
    let changed: Vec<usize> = (0..files.len()).filter(|index| results[*index].is_none()).collect();
    if !changed.is_empty() {
        let previous: Vec<Option<Arc<CachedFile>>> =
            changed.iter().map(|index| cache.get(&files[*index].path)).collect();
        let next = AtomicUsize::new(0);
        let read: Vec<Mutex<Option<Arc<CachedFile>>>> = changed.iter().map(|_| Mutex::new(None)).collect();
        std::thread::scope(|scope| {
            for _ in 0..READ_CONCURRENCY.min(changed.len()) {
                scope.spawn(|| {
                    loop {
                        let slot = next.fetch_add(1, Ordering::Relaxed);
                        let Some(index) = changed.get(slot) else { break };
                        let parsed = read_changed(&files[*index], format, previous[slot].as_deref());
                        *read[slot].lock().unwrap() = parsed;
                    }
                });
            }
        });
        for (slot, index) in changed.iter().enumerate() {
            let parsed = read[slot].lock().unwrap().take();
            if let Some(parsed) = &parsed {
                cache.store(files[*index].path.clone(), parsed.clone());
            }
            results[*index] = parsed;
        }
    }
    results.into_iter().map(|parsed| ScannedFile { format, parsed }).collect()
}
