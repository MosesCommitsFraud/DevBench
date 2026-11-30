//! What a request would cost at API prices. The prices are LiteLLM's public table; a model the
//! table does not list stays unpriced rather than counting as free.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use devbench_proto::{PricingStatus, UsageCategoryCost, UsagePricing, UsageTokens};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Map, Value};

use super::records::{UsageRecord, UsageSpeed};
use super::val;
use crate::time::{now_ms, secs};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TokenRates {
    pub input_cost_per_token: f64,
    pub output_cost_per_token: f64,
    pub cache_read_cost_per_token: f64,
    pub cache_creation_cost_per_token: f64,
    /// Cache writes with a 1-hour TTL; the 5-minute rate when none is published.
    pub cache_creation_1h_cost_per_token: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpeedRates {
    pub standard: TokenRates,
    pub fast: Option<TokenRates>,
    pub ultrafast: Option<TokenRates>,
}

impl SpeedRates {
    fn at(&self, speed: UsageSpeed) -> Option<TokenRates> {
        match speed {
            UsageSpeed::Standard => Some(self.standard),
            UsageSpeed::Fast => self.fast,
            UsageSpeed::Ultrafast => self.ultrafast,
        }
    }
}

/// A request whose prompt is longer than `threshold_tokens` bills every token at this tier.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextTier {
    pub threshold_tokens: u64,
    pub rate: SpeedRates,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelRate {
    pub base: SpeedRates,
    /// By falling threshold.
    pub context_tiers: Vec<ContextTier>,
}

/// Rates by lowercased model name, in the table's order.
#[derive(Clone, Debug, Default)]
pub struct RateTable {
    rates: IndexMap<String, Arc<ModelRate>>,
}

fn finite(entry: &Map<String, Value>, key: &str) -> Option<f64> {
    val::number(entry.get(key))
}

#[derive(Clone, Copy)]
enum CacheField {
    Read,
    Creation,
    Creation1h,
}

impl TokenRates {
    fn field(&self, field: CacheField) -> f64 {
        match field {
            CacheField::Read => self.cache_read_cost_per_token,
            CacheField::Creation => self.cache_creation_cost_per_token,
            CacheField::Creation1h => self.cache_creation_1h_cost_per_token,
        }
    }

    fn scaled(&self, multiple: f64) -> TokenRates {
        TokenRates {
            input_cost_per_token: self.input_cost_per_token * multiple,
            output_cost_per_token: self.output_cost_per_token * multiple,
            cache_read_cost_per_token: self.cache_read_cost_per_token * multiple,
            cache_creation_cost_per_token: self.cache_creation_cost_per_token * multiple,
            cache_creation_1h_cost_per_token: self.cache_creation_1h_cost_per_token * multiple,
        }
    }
}

// Missing cache rates fall back to the input price, a missing 1-hour write rate to the 5-minute one.
fn read_token_rates(
    entry: &Map<String, Value>,
    suffix: &str,
    standard: Option<&TokenRates>,
    output_fallback: Option<f64>,
) -> Option<TokenRates> {
    let input = finite(entry, &format!("input_cost_per_token{suffix}"))?;
    let output = finite(entry, &format!("output_cost_per_token{suffix}")).or(output_fallback)?;
    let cache_rate = |name: &str, field: CacheField, fallback: f64| {
        finite(entry, &format!("{name}{suffix}")).unwrap_or_else(|| match standard {
            Some(standard) if standard.input_cost_per_token > 0.0 => {
                standard.field(field) / standard.input_cost_per_token * input
            }
            _ => fallback,
        })
    };
    let cache_creation = cache_rate("cache_creation_input_token_cost", CacheField::Creation, input);
    Some(TokenRates {
        input_cost_per_token: input,
        output_cost_per_token: output,
        cache_read_cost_per_token: cache_rate("cache_read_input_token_cost", CacheField::Read, input),
        cache_creation_cost_per_token: cache_creation,
        cache_creation_1h_cost_per_token: cache_rate(
            "cache_creation_input_token_cost_above_1hr",
            CacheField::Creation1h,
            cache_creation,
        ),
    })
}

fn fast_multiplier(entry: &Map<String, Value>) -> Option<f64> {
    val::object(entry.get("provider_specific_entry"))
        .and_then(|specific| val::number(specific.get("fast")))
        .filter(|fast| *fast > 0.0)
}

fn read_speed_rates(entry: &Map<String, Value>, standard: TokenRates, suffix: &str) -> SpeedRates {
    let fast = match fast_multiplier(entry) {
        Some(multiple) => Some(standard.scaled(multiple)),
        None => read_token_rates(entry, &format!("{suffix}_priority"), Some(&standard), None),
    };
    SpeedRates {
        standard,
        fast,
        ultrafast: read_token_rates(entry, &format!("{suffix}_ultrafast"), Some(&standard), None),
    }
}

fn context_tier_key() -> &'static Regex {
    static KEY: OnceLock<Regex> = OnceLock::new();
    KEY.get_or_init(|| Regex::new(r"^input_cost_per_token_above_(\d{1,7})k_tokens(?:_priority|_ultrafast)?$").unwrap())
}

// Fields a tier leaves out fall back to the base rates.
fn read_context_tiers(entry: &Map<String, Value>, base: TokenRates) -> Vec<ContextTier> {
    let mut thresholds: Vec<&str> = Vec::new();
    for key in entry.keys() {
        if let Some(found) = context_tier_key().captures(key)
            && let Some(threshold) = found.get(1)
            && !thresholds.contains(&threshold.as_str())
        {
            thresholds.push(threshold.as_str());
        }
    }
    let mut tiers: Vec<ContextTier> = thresholds
        .into_iter()
        .map(|threshold| {
            let suffix = format!("_above_{threshold}k_tokens");
            let standard =
                read_token_rates(entry, &suffix, Some(&base), Some(base.output_cost_per_token)).unwrap_or(base);
            ContextTier {
                threshold_tokens: threshold.parse::<u64>().unwrap_or(0) * 1_000,
                rate: read_speed_rates(entry, standard, &suffix),
            }
        })
        .collect();
    tiers.sort_by_key(|tier| std::cmp::Reverse(tier.threshold_tokens));
    tiers
}

// LiteLLM's prefixes for the model makers' own APIs; their price beats a cloud's or a reseller's for a bare name.
const FIRST_PARTY_PROVIDERS: [&str; 2] = ["anthropic", "openai"];

fn normalize_rate_key(model: &str) -> String {
    model.trim().to_lowercase()
}

fn bare_model_name(key: &str) -> &str {
    key.rsplit_once('/').map_or(key, |(_, bare)| bare)
}

// Claude's bracketed context variants ("…[1m]") are priced at the base name, the only one the table knows.
fn strip_variant_suffix(key: &str) -> &str {
    key.split_once('[').map_or(key, |(base, _)| base)
}

// Placeholders are not billed; a bare family name does not say which generation it means.
const UNPRICEABLE_MODELS: [&str; 6] = ["<synthetic>", "synthetic", "opus", "sonnet", "haiku", "fable"];

impl RateTable {
    /// Models without an input or an output price are dropped, so cost is never understated.
    pub fn parse(document: &Value) -> RateTable {
        let mut rates: IndexMap<String, Arc<ModelRate>> = IndexMap::new();
        let Some(document) = document.as_object() else { return RateTable::default() };
        for (name, raw) in document {
            let Some(entry) = raw.as_object() else { continue };
            let Some(standard) = read_token_rates(entry, "", None, None) else { continue };
            let key = normalize_rate_key(name);
            if key.is_empty() {
                continue;
            }
            rates.insert(
                key,
                Arc::new(ModelRate {
                    base: read_speed_rates(entry, standard, ""),
                    context_tiers: read_context_tiers(entry, standard),
                }),
            );
        }

        // "anthropic/claude-…" also answers to the bare name, unless the table lists that itself.
        let mut aliases: IndexMap<String, (Arc<ModelRate>, bool)> = IndexMap::new();
        for (key, rate) in &rates {
            let Some((provider, _)) = key.split_once('/') else { continue };
            let alias = bare_model_name(key);
            if alias.is_empty() || rates.contains_key(alias) {
                continue;
            }
            let first_party = FIRST_PARTY_PROVIDERS.contains(&provider);
            let replace = match aliases.get(alias) {
                None => true,
                Some((_, held_first_party)) => first_party && !held_first_party,
            };
            if replace {
                aliases.insert(alias.to_string(), (rate.clone(), first_party));
            }
        }
        for (alias, (rate, _)) in aliases {
            rates.insert(alias, rate);
        }
        RateTable { rates }
    }

    pub fn len(&self) -> usize {
        self.rates.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rates.is_empty()
    }

    pub fn lookup(&self, model: &str) -> Option<Arc<ModelRate>> {
        let normalized = normalize_rate_key(model);
        let key = strip_variant_suffix(&normalized);
        let bare = bare_model_name(key);
        if bare.is_empty() || UNPRICEABLE_MODELS.contains(&bare) {
            return None;
        }
        self.rates.get(key).or_else(|| self.rates.get(bare)).cloned()
    }
}

// A tier without the asked speed keeps the base tier's rate for that speed.
fn rates_at(rate: &ModelRate, speed: UsageSpeed, totals: &UsageTokens) -> TokenRates {
    let prompt = totals.uncached_input + totals.cache_read + totals.cache_write;
    let tier = rate.context_tiers.iter().find(|candidate| prompt > candidate.threshold_tokens).map(|tier| &tier.rate);
    tier.and_then(|tier| tier.at(speed))
        .or_else(|| rate.base.at(speed))
        .unwrap_or_else(|| tier.map_or(rate.base.standard, |tier| tier.standard))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CostSource {
    ProviderReported,
    ModelPriced,
    Unpriced,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PricedUsage {
    pub cost_usd: f64,
    pub cost_source: CostSource,
    pub category_cost_usd: Option<UsageCategoryCost>,
    pub speed_premium_usd: f64,
}

fn cost_by_category(record: &UsageRecord, rates: &TokenRates) -> UsageCategoryCost {
    let totals = &record.totals;
    let one_hour = record.cache_creation_1h_tokens.min(totals.cache_write);
    UsageCategoryCost {
        input: totals.uncached_input as f64 * rates.input_cost_per_token,
        cache_read: totals.cache_read as f64 * rates.cache_read_cost_per_token,
        cache_write: (totals.cache_write - one_hour) as f64 * rates.cache_creation_cost_per_token
            + one_hour as f64 * rates.cache_creation_1h_cost_per_token,
        output: totals.output as f64 * rates.output_cost_per_token,
    }
}

fn sum_categories(cost: &UsageCategoryCost) -> f64 {
    cost.input + cost.cache_read + cost.cache_write + cost.output
}

/// Reasoning tokens are part of the output tokens and are not charged twice.
pub fn price_usage(rate: Option<&ModelRate>, record: &UsageRecord) -> PricedUsage {
    let reported = record.reported_cost_usd.filter(|cost| cost.is_finite());
    let unsplit = |cost_usd: f64, cost_source: CostSource| PricedUsage {
        cost_usd,
        cost_source,
        category_cost_usd: None,
        speed_premium_usd: 0.0,
    };
    let Some(rate) = rate else {
        return match reported {
            None => unsplit(0.0, CostSource::Unpriced),
            Some(reported) => unsplit(reported, CostSource::ProviderReported),
        };
    };

    let list_cost = cost_by_category(record, &rates_at(rate, record.speed, &record.totals));
    let list_cost_usd = sum_categories(&list_cost);
    if let Some(reported) = reported
        && list_cost_usd <= 0.0
    {
        return unsplit(reported, CostSource::ProviderReported);
    }
    let premium_usd = if record.speed == UsageSpeed::Standard {
        0.0
    } else {
        list_cost_usd - sum_categories(&cost_by_category(record, &rates_at(rate, UsageSpeed::Standard, &record.totals)))
    };
    let scale = reported.map_or(1.0, |reported| reported / list_cost_usd);
    PricedUsage {
        cost_usd: reported.unwrap_or(list_cost_usd),
        cost_source: if reported.is_some() { CostSource::ProviderReported } else { CostSource::ModelPriced },
        category_cost_usd: Some(UsageCategoryCost {
            input: list_cost.input * scale,
            cache_read: list_cost.cache_read * scale,
            cache_write: list_cost.cache_write * scale,
            output: list_cost.output * scale,
        }),
        speed_premium_usd: premium_usd * scale,
    }
}

/// What the cache reads would have cost more as plain input.
pub fn cache_savings_usd(rate: Option<&ModelRate>, record: &UsageRecord) -> f64 {
    let Some(rate) = rate else { return 0.0 };
    let rates = rates_at(rate, record.speed, &record.totals);
    record.totals.cache_read as f64 * (rates.input_cost_per_token - rates.cache_read_cost_per_token)
}

// ---------------------------------------------------------------------------------------------
// Where the table comes from

const RATES_URL: &str = "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const RATES_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// After a failed download the next try waits this long.
const RATES_RETRY_MS: i64 = 10 * 60 * 1000;

/// Only the models of the two providers are kept: the whole table is several megabytes.
fn keep_known_providers(document: Value) -> Value {
    static KEPT_MODEL: OnceLock<Regex> = OnceLock::new();
    let kept = KEPT_MODEL.get_or_init(|| Regex::new(r"claude|gpt|codex|(^|/)o\d").unwrap());
    match document {
        Value::Object(map) => {
            Value::Object(map.into_iter().filter(|(name, _)| kept.is_match(&name.to_lowercase())).collect())
        }
        _ => Value::Object(Map::new()),
    }
}

/// The table and what the usage page says about it.
#[derive(Clone, Debug)]
pub struct Rates {
    pub table: Arc<RateTable>,
    pub pricing: UsagePricing,
}

/// Where the usage service gets its prices; tests give a fixed table.
pub trait RateProvider: Send + Sync {
    fn get(&self) -> Rates;
}

impl RateProvider for Rates {
    fn get(&self) -> Rates {
        self.clone()
    }
}

type Fetch = Box<dyn Fn() -> anyhow::Result<Value> + Send + Sync>;

struct Held {
    table: Arc<RateTable>,
    fetched_at: i64,
}

/// The price table, kept in a file for a day. A stale or missing table is fetched before it is
/// used; when that fails, the old one is used, and without one usage simply has no cost.
pub struct RateSource {
    cache_file: PathBuf,
    fetch: Fetch,
    held: Mutex<(Option<Held>, i64)>,
}

impl RateSource {
    pub fn new(cache_file: PathBuf) -> RateSource {
        RateSource::with_fetch(cache_file, Box::new(download_rates))
    }

    pub fn with_fetch(cache_file: PathBuf, fetch: Fetch) -> RateSource {
        RateSource { cache_file, fetch, held: Mutex::new((None, 0)) }
    }

    fn read_cache(&self, held: &mut Option<Held>) {
        if held.is_some() {
            return;
        }
        // a missing or broken cache file is as good as none
        let Ok(text) = std::fs::read_to_string(&self.cache_file) else { return };
        let Ok(saved) = serde_json::from_str::<Value>(&text) else { return };
        let table = RateTable::parse(saved.get("document").unwrap_or(&Value::Null));
        if let Some(fetched_at) = saved.get("fetchedAt").and_then(Value::as_f64)
            && !table.is_empty()
        {
            *held = Some(Held { table: Arc::new(table), fetched_at: fetched_at as i64 });
        }
    }

    fn refresh(&self, held: &mut Option<Held>) {
        // offline, or GitHub did not answer: what is held stays
        let Ok(document) = (self.fetch)() else { return };
        let document = keep_known_providers(document);
        let table = RateTable::parse(&document);
        if table.is_empty() {
            return;
        }
        let fetched_at = now_ms();
        *held = Some(Held { table: Arc::new(table), fetched_at });
        if let Some(folder) = self.cache_file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let saved = serde_json::json!({ "fetchedAt": fetched_at, "document": document });
        let _ = std::fs::write(&self.cache_file, saved.to_string());
    }
}

impl RateProvider for RateSource {
    fn get(&self) -> Rates {
        // one caller fetches; the others wait for its table instead of fetching it again
        let mut guard = self.held.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (held, last_attempt_at) = &mut *guard;
        self.read_cache(held);
        let now = now_ms();
        let stale = held.as_ref().is_none_or(|held| now - held.fetched_at > RATES_TTL_MS);
        if stale && now - *last_attempt_at > RATES_RETRY_MS {
            *last_attempt_at = now;
            self.refresh(held);
        }
        match held {
            None => Rates {
                table: Arc::new(RateTable::default()),
                pricing: UsagePricing { status: PricingStatus::Unavailable, fetched_at: None, known_models: 0 },
            },
            Some(held) => Rates {
                table: held.table.clone(),
                pricing: UsagePricing {
                    status: if now_ms() - held.fetched_at <= RATES_TTL_MS {
                        PricingStatus::Fresh
                    } else {
                        PricingStatus::Cached
                    },
                    fetched_at: Some(secs(held.fetched_at)),
                    known_models: held.table.len() as u64,
                },
            },
        }
    }
}

fn download_rates() -> anyhow::Result<Value> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).build().into();
    let mut response = agent.get(RATES_URL).call()?;
    // the whole table is a few megabytes, more than ureq reads by default
    Ok(response.body_mut().with_config().limit(64 * 1024 * 1024).read_json::<Value>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use devbench_proto::UsageProvider;

    fn record(model: &str, totals: UsageTokens, speed: UsageSpeed, reported: Option<f64>) -> UsageRecord {
        UsageRecord {
            provider: UsageProvider::Claude,
            timestamp_ms: 0,
            model: model.into(),
            session_id: String::new(),
            folder: String::new(),
            totals,
            cache_creation_1h_tokens: 0,
            reported_cost_usd: reported,
            speed,
            dedupe_key: None,
        }
    }

    #[test]
    fn bare_names_prefer_the_makers_own_price() {
        let table = RateTable::parse(&serde_json::json!({
            "bedrock/claude-x": { "input_cost_per_token": 5.0, "output_cost_per_token": 5.0 },
            "anthropic/claude-x": { "input_cost_per_token": 1.0, "output_cost_per_token": 2.0 },
            "openrouter/claude-x": { "input_cost_per_token": 9.0, "output_cost_per_token": 9.0 },
            "no-output": { "input_cost_per_token": 1.0 },
        }));
        assert_eq!(table.lookup("Claude-X[1m]").unwrap().base.standard.input_cost_per_token, 1.0);
        assert!(table.lookup("no-output").is_none());
        assert!(table.lookup("opus").is_none());
    }

    #[test]
    fn long_prompts_and_fast_requests_bill_at_their_tier() {
        let table = RateTable::parse(&serde_json::json!({
            "claude-y": {
                "input_cost_per_token": 1.0,
                "output_cost_per_token": 2.0,
                "cache_read_input_token_cost": 0.1,
                "input_cost_per_token_above_200k_tokens": 2.0,
                "provider_specific_entry": { "fast": 6.0 },
            },
        }));
        let rate = table.lookup("claude-y").unwrap();
        assert_eq!(rate.context_tiers.len(), 1);
        // the tier has no output price of its own and keeps the base one; its cache read scales with input
        let tier = rate.context_tiers[0].rate.standard;
        assert_eq!((tier.output_cost_per_token, tier.cache_read_cost_per_token), (2.0, 0.2));

        let small = UsageTokens { uncached_input: 10, output: 1, ..Default::default() };
        assert_eq!(price_usage(Some(&rate), &record("claude-y", small, UsageSpeed::Standard, None)).cost_usd, 12.0);
        let fast = price_usage(Some(&rate), &record("claude-y", small, UsageSpeed::Fast, None));
        assert_eq!((fast.cost_usd, fast.speed_premium_usd), (72.0, 60.0));
        let big = UsageTokens { uncached_input: 200_001, ..Default::default() };
        assert_eq!(price_usage(Some(&rate), &record("claude-y", big, UsageSpeed::Standard, None)).cost_usd, 400_002.0);

        // a reported cost wins and the categories are scaled to it
        let reported = price_usage(Some(&rate), &record("claude-y", small, UsageSpeed::Standard, Some(6.0)));
        assert_eq!(reported.cost_source, CostSource::ProviderReported);
        assert_eq!(reported.category_cost_usd.unwrap().input, 5.0);
        assert_eq!(
            price_usage(None, &record("x", small, UsageSpeed::Standard, None)).cost_source,
            CostSource::Unpriced
        );
    }

    #[test]
    fn the_table_is_fetched_once_and_kept_in_its_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("usage-rates.json");
        let calls = Arc::new(Mutex::new(0));
        let counter = calls.clone();
        let source = RateSource::with_fetch(
            file.clone(),
            Box::new(move || {
                *counter.lock().unwrap() += 1;
                Ok(
                    serde_json::json!({ "claude-z": { "input_cost_per_token": 1.0, "output_cost_per_token": 1.0 }, "llama": { "input_cost_per_token": 1.0, "output_cost_per_token": 1.0 } }),
                )
            }),
        );
        let rates = source.get();
        assert_eq!((rates.pricing.status, rates.pricing.known_models), (PricingStatus::Fresh, 1));
        source.get();
        assert_eq!(*calls.lock().unwrap(), 1);

        let offline = RateSource::with_fetch(file, Box::new(|| anyhow::bail!("offline")));
        assert_eq!(offline.get().pricing.known_models, 1);
    }
}
