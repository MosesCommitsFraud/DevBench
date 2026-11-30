//! Usage from made-up transcripts of both agents: what counts once, what it costs, what a second
//! read finds.

use std::fs;
use std::io::Write;
use std::sync::Arc;

use devbench_proto::{
    PricingStatus, UsagePricing, UsageProvider, UsageResolution, UsageSourceStatus, UsageTokens, UsageWindow,
};
use devbench_providers::usage::pricing::{RateTable, Rates};
use devbench_providers::usage::records::{CodexScanState, TranscriptFormat, parse_claude_line, parse_codex_line};
use devbench_providers::usage::{TranscriptDirectory, UsageService, check_window};
use serde_json::{Value, json};

fn claude_line(id: &str, at: &str, usage: Value, model: &str) -> String {
    json!({ "type": "assistant", "timestamp": at, "sessionId": "s1", "requestId": format!("req-{id}"), "message": { "id": id, "model": model, "usage": usage } })
        .to_string()
}

fn codex_line(kind: &str, at: &str, payload: Value) -> String {
    json!({ "type": kind, "timestamp": at, "payload": payload }).to_string()
}

fn tokens(input: u64, cached: u64, output: u64) -> Value {
    json!({ "input_tokens": input, "cached_input_tokens": cached, "output_tokens": output, "reasoning_output_tokens": 0, "total_tokens": input + output })
}

fn rates() -> Rates {
    Rates {
        table: Arc::new(RateTable::parse(&json!({
            "anthropic/claude-test": { "input_cost_per_token": 0.000001, "output_cost_per_token": 0.000002, "cache_read_input_token_cost": 0.0000001 },
        }))),
        pricing: UsagePricing { status: PricingStatus::Fresh, fetched_at: None, known_models: 1 },
    }
}

fn days(since: &str, until: &str, zone: &str) -> UsageWindow {
    UsageWindow {
        since_day: since.into(),
        until_day: until.into(),
        time_zone: zone.into(),
        resolution: UsageResolution::Day,
        since: None,
        until: None,
    }
}

/// Seconds since 1970 of an ISO time.
fn at(iso: &str) -> u64 {
    iso.parse::<jiff::Timestamp>().unwrap().as_second() as u64
}

#[test]
fn a_claude_code_answer_becomes_one_record_placeholders_and_other_lines_none() {
    let records = parse_claude_line(&claude_line(
        "m1",
        "2026-03-01T10:00:00Z",
        json!({ "input_tokens": 10, "cache_read_input_tokens": 90, "output_tokens": 5 }),
        "claude-test",
    ));
    let record = &records[0];
    assert_eq!(record.provider, UsageProvider::Claude);
    assert_eq!(
        (record.model.as_str(), record.session_id.as_str(), record.dedupe_key.as_deref()),
        ("claude-test", "s1", Some("m1:req-m1"))
    );
    assert_eq!(
        record.totals,
        UsageTokens { uncached_input: 10, cache_read: 90, cache_write: 0, output: 5, reasoning: 0 }
    );
    assert!(
        parse_claude_line(&claude_line("m2", "2026-03-01T10:00:00Z", json!({ "input_tokens": 1 }), "<synthetic>"))
            .is_empty()
    );
    assert!(parse_claude_line(&json!({ "type": "user", "message": { "usage": {} } }).to_string()).is_empty());
    assert!(parse_claude_line("not json").is_empty());
}

#[test]
fn codex_bills_each_request_once_and_takes_the_cached_part_out_of_the_input() {
    let mut state = CodexScanState::default();
    parse_codex_line(
        &codex_line("session_meta", "2026-03-01T10:00:00Z", json!({ "id": "thread-1", "cwd": "/work/app" })),
        &mut state,
    );
    parse_codex_line(&codex_line("turn_context", "2026-03-01T10:00:01Z", json!({ "model": "gpt-test" })), &mut state);
    let first = codex_line(
        "event_msg",
        "2026-03-01T10:00:05Z",
        json!({ "type": "token_count", "info": { "last_token_usage": tokens(100, 40, 10), "total_token_usage": tokens(100, 40, 10) } }),
    );
    let records = parse_codex_line(&first, &mut state);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].folder, "/work/app");
    assert_eq!(
        (records[0].provider, records[0].model.as_str(), records[0].session_id.as_str()),
        (UsageProvider::Codex, "gpt-test", "thread-1")
    );
    assert_eq!(
        (records[0].totals.uncached_input, records[0].totals.cache_read, records[0].totals.output),
        (60, 40, 10)
    );
    // the same counters again are a repeat, not another request
    assert!(parse_codex_line(&first, &mut state).is_empty());
    let second = parse_codex_line(
        &codex_line(
            "event_msg",
            "2026-03-01T10:00:20Z",
            json!({ "type": "token_count", "info": { "last_token_usage": tokens(50, 0, 5), "total_token_usage": tokens(150, 40, 15) } }),
        ),
        &mut state,
    );
    assert_eq!(second.len(), 1);
    assert_eq!(state.malformed_records, 0);
}

#[test]
fn copies_of_a_request_count_once_days_and_sessions_are_kept_apart_cost_follows_the_price_table() {
    let window = days("2026-03-01", "2026-03-02", "UTC");
    let root = tempfile::tempdir().unwrap();
    let claude_dir = root.path().join("claude").join("project");
    let codex_dir = root.path().join("codex").join("2026").join("03").join("01");
    fs::create_dir_all(&claude_dir).unwrap();
    fs::create_dir_all(&codex_dir).unwrap();
    let claude_file = claude_dir.join("a.jsonl");

    let usage = json!({ "input_tokens": 1_000_000, "cache_read_input_tokens": 1_000_000, "output_tokens": 1_000_000 });
    let mut partial = usage.clone();
    partial["output_tokens"] = json!(10);
    let lines = [
        // the first block of a streamed answer carries less than the last one
        claude_line("m1", "2026-03-01T10:00:00Z", partial, "claude-test"),
        claude_line("m1", "2026-03-01T10:00:00Z", usage.clone(), "claude-test"),
        claude_line("m2", "2026-03-02T09:00:00Z", json!({ "input_tokens": 5, "output_tokens": 5 }), "unknown-model"),
        claude_line("m3", "2026-02-20T09:00:00Z", usage.clone(), "claude-test"),
    ];
    fs::write(&claude_file, lines.join("\n") + "\n").unwrap();
    // a resumed session repeats the answers of the one it continues
    fs::write(claude_dir.join("b.jsonl"), claude_line("m1", "2026-03-01T10:00:00Z", usage, "claude-test") + "\n")
        .unwrap();
    let codex = [
        codex_line("session_meta", "2026-03-01T10:00:00Z", json!({ "id": "thread-1" })),
        codex_line("turn_context", "2026-03-01T10:00:01Z", json!({ "model": "gpt-test" })),
        codex_line(
            "event_msg",
            "2026-03-01T10:00:05Z",
            json!({ "type": "token_count", "info": { "last_token_usage": tokens(100, 40, 10), "total_token_usage": tokens(100, 40, 10) } }),
        ),
    ];
    fs::write(codex_dir.join("rollout-1.jsonl"), codex.join("\n") + "\n").unwrap();

    let base = root.path().to_path_buf();
    let service = UsageService::with(
        Box::new(rates()),
        Box::new(move || {
            vec![
                TranscriptDirectory { format: TranscriptFormat::Claude, dir: base.join("claude") },
                TranscriptDirectory { format: TranscriptFormat::Codex, dir: base.join("codex") },
                TranscriptDirectory { format: TranscriptFormat::Codex, dir: base.join("nowhere") },
            ]
        }),
    );

    let summary = service.summary(&window).unwrap();
    let priced = summary.buckets.iter().find(|bucket| bucket.model == "claude-test").unwrap();
    assert_eq!(
        (priced.day.as_str(), priced.provider, priced.records, priced.unpriced_records),
        ("2026-03-01", UsageProvider::Claude, 1, 0)
    );
    assert_eq!(priced.tokens.output, 1_000_000);
    // 1M input at $1, 1M cache reads at $0.10, 1M output at $2
    assert!((priced.cost_usd - 3.1).abs() < 1e-6);
    assert!((priced.cache_savings_usd - 0.9).abs() < 1e-6);
    let unknown = summary.buckets.iter().find(|bucket| bucket.model == "unknown-model").unwrap();
    assert_eq!(
        (unknown.day.as_str(), unknown.cost_usd, unknown.unpriced_records, unknown.unpriced_tokens),
        ("2026-03-02", 0.0, 1, 10)
    );
    let codex = summary.buckets.iter().find(|bucket| bucket.provider == UsageProvider::Codex).unwrap();
    assert_eq!((codex.model.as_str(), codex.records), ("gpt-test", 1));
    assert_eq!(summary.buckets.len(), 3);
    let sources: Vec<_> =
        summary.sources.iter().map(|source| (source.provider, source.status, source.sessions)).collect();
    assert_eq!(
        sources,
        [
            (UsageProvider::Claude, UsageSourceStatus::Ok, 1),
            (UsageProvider::Codex, UsageSourceStatus::Ok, 1),
            (UsageProvider::Codex, UsageSourceStatus::Missing, 0)
        ]
    );

    // what is appended later is read from where the last read ended, and counted once
    let mut file = fs::OpenOptions::new().append(true).open(&claude_file).unwrap();
    writeln!(
        file,
        "{}",
        claude_line("m4", "2026-03-02T11:00:00Z", json!({ "input_tokens": 7, "output_tokens": 3 }), "claude-test")
    )
    .unwrap();
    drop(file);
    let again = service.summary(&window).unwrap();
    let records: u64 =
        again.buckets.iter().filter(|bucket| bucket.model == "claude-test").map(|bucket| bucket.records).sum();
    assert_eq!(records, 2);

    // the second read is of the cache and the one appended line
    assert!(again.scan_ms < 1000, "{} ms", again.scan_ms);

    // as the app gets it
    let json = serde_json::to_value(&again).unwrap();
    assert_eq!(json["window"]["since_day"], "2026-03-01");
    assert_eq!(json["window"]["resolution"], "day");
    assert!(json["window"].get("since").is_none());
    assert_eq!(json["sources"][2]["status"], "missing");
    assert_eq!(json["pricing"]["status"], "fresh");
}

#[test]
fn a_window_by_the_hour_needs_its_bounds() {
    let hours = UsageWindow { resolution: UsageResolution::Hour, ..days("2026-03-01", "2026-03-02", "UTC") };
    assert!(check_window(&hours).is_err());
    assert!(check_window(&days("yesterday", "2026-03-02", "UTC")).is_err());
    assert!(check_window(&days("2026-03-03", "2026-03-02", "UTC")).is_err(), "the first day after the last");
    let since = at("2026-03-01T10:00:00Z");
    let window =
        check_window(&UsageWindow { since: Some(since), until: Some(since + 24 * 3600), ..hours.clone() }).unwrap();
    assert_eq!((window.resolution, window.since), (UsageResolution::Hour, Some(since)));
    assert!(check_window(&UsageWindow { since: Some(since), until: Some(since + 49 * 3600), ..hours }).is_err());
    // an unknown zone counts in UTC, none in the host's own
    assert_eq!(check_window(&days("2026-03-01", "2026-03-02", "Mars/Olympus")).unwrap().time_zone, "UTC");
    assert_eq!(check_window(&days("2026-03-01", "2026-03-02", "Europe/Berlin")).unwrap().time_zone, "Europe/Berlin");
    assert!(!check_window(&days("2026-03-01", "2026-03-02", "")).unwrap().time_zone.is_empty());
}

#[test]
fn hours_and_days_follow_the_windows_zone() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("claude").join("project");
    fs::create_dir_all(&dir).unwrap();
    // 23:30 UTC is already the next day in Berlin
    let lines = [
        claude_line("m1", "2026-03-01T23:30:00Z", json!({ "input_tokens": 1, "output_tokens": 1 }), "claude-test"),
        claude_line("m2", "2026-03-01T22:10:00Z", json!({ "input_tokens": 2, "output_tokens": 2 }), "claude-test"),
    ];
    fs::write(dir.join("a.jsonl"), lines.join("\n") + "\n").unwrap();
    let base = root.path().join("claude");
    let service = UsageService::with(
        Box::new(rates()),
        Box::new(move || vec![TranscriptDirectory { format: TranscriptFormat::Claude, dir: base.clone() }]),
    );
    let berlin = service.summary(&days("2026-03-02", "2026-03-02", "Europe/Berlin")).unwrap();
    assert_eq!(berlin.buckets.iter().map(|b| b.records).sum::<u64>(), 1, "only 23:30 UTC is March 2 in Berlin");
    assert_eq!(berlin.buckets[0].day, "2026-03-02");

    let since = at("2026-03-01T22:00:00Z");
    let hourly = UsageWindow {
        resolution: UsageResolution::Hour,
        since: Some(since),
        until: Some(since + 2 * 3600),
        ..days("2026-03-01", "2026-03-02", "UTC")
    };
    let hours = service.summary(&hourly).unwrap();
    let starts: Vec<_> = hours.buckets.iter().map(|b| (b.hour_start, b.records)).collect();
    assert_eq!(starts, [(Some(since), 1), (Some(since + 3600), 1)]);
}

#[test]
fn broken_lines_are_skipped_and_unknown_fields_ignored() {
    // a field neither agent writes today changes nothing
    let mut line: Value = serde_json::from_str(&claude_line(
        "m1",
        "2026-03-01T10:00:00Z",
        json!({ "input_tokens": 3, "output_tokens": 4, "brand_new": { "x": 1 } }),
        "claude-test",
    ))
    .unwrap();
    line["also_new"] = json!([1, 2]);
    let records = parse_claude_line(&line.to_string());
    assert_eq!((records.len(), records[0].totals.uncached_input, records[0].totals.output), (1, 3, 4));
    // cut off mid-line, or a count that is not one
    assert!(parse_claude_line(r#"{"type":"assistant","message":{"usage":{"input_tok"#).is_empty());
    assert!(
        parse_claude_line(&claude_line("m2", "not a time", json!({ "input_tokens": 1 }), "claude-test")).is_empty(),
        "without a time a request cannot be placed in a day"
    );

    let mut state = CodexScanState::default();
    parse_codex_line(
        &codex_line("turn_context", "2026-03-01T10:00:01Z", json!({ "model": "gpt-test", "new": true })),
        &mut state,
    );
    assert!(parse_codex_line("{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_cou", &mut state).is_empty());
    // more cached than input: not usage, and counted as malformed
    let wrong = codex_line(
        "event_msg",
        "2026-03-01T10:00:05Z",
        json!({ "type": "token_count", "info": { "last_token_usage": tokens(10, 40, 1), "total_token_usage": tokens(10, 40, 1) } }),
    );
    assert!(parse_codex_line(&wrong, &mut state).is_empty());
    assert_eq!(state.malformed_records, 1);
}

#[test]
fn transcripts_are_looked_for_in_the_agents_folders() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let found = |env: &[(&str, &str)]| -> Vec<(TranscriptFormat, std::path::PathBuf)> {
        let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        devbench_providers::usage::transcript_directories(home, |name| {
            env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
        })
        .into_iter()
        .map(|d| (d.format, d.dir))
        .collect()
    };
    assert_eq!(
        found(&[]),
        [
            (TranscriptFormat::Claude, home.join(".claude").join("projects")),
            (TranscriptFormat::Codex, home.join(".codex").join("sessions")),
        ]
    );
    // a folder of its own counts as well as the usual one, which sessions without the variable use
    let other = home.join("elsewhere");
    let other_text = other.display().to_string();
    let codex = home.join("codex-home");
    let codex_text = codex.display().to_string();
    assert_eq!(
        found(&[("CLAUDE_CONFIG_DIR", &other_text), ("CODEX_HOME", &codex_text)]),
        [
            (TranscriptFormat::Claude, other.join("projects")),
            (TranscriptFormat::Claude, home.join(".claude").join("projects")),
            (TranscriptFormat::Codex, codex.join("sessions")),
        ]
    );
}

/// Run by hand: `cargo test -p devbench-providers --test usage this_hosts_usage -- --ignored --nocapture`.
/// Reads this computer's real transcripts (nothing is written but a price table in the temp
/// folder) and prints the last 30 days by model, and how long a first and a second read take.
#[test]
#[ignore = "reads this computer's transcripts and fetches the price table"]
fn this_hosts_usage() {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap();
    let rates = std::env::temp_dir().join("devbench-usage-rates-test.json");
    let service = UsageService::new(rates, home.into());
    let today = jiff::Zoned::now().date();
    let window = days(&(today - jiff::Span::new().days(29)).to_string(), &today.to_string(), "");
    let first = service.summary(&window).unwrap();
    let second = service.summary(&window).unwrap();
    assert_eq!(first.buckets, second.buckets);
    let mut by_model: std::collections::BTreeMap<String, (u64, u64, f64)> = Default::default();
    for b in &first.buckets {
        let e = by_model.entry(format!("{} {}", b.provider.as_str(), b.model)).or_default();
        e.0 += b.records;
        e.1 += b.tokens.total();
        e.2 += b.cost_usd;
    }
    for (model, (records, tokens, cost)) in by_model {
        eprintln!("{model}: {records} requests, {tokens} tokens, ${cost:.2}");
    }
    for s in &first.sources {
        eprintln!(
            "{:?}: {:?}, {} files, {} sessions {:?}",
            s.provider, s.status, s.scanned_files, s.sessions, s.message
        );
    }
    let with_folder = first.sessions.iter().filter(|s| !s.folder.is_empty()).count();
    eprintln!("{} sessions, {with_folder} with a folder; the three most expensive:", first.sessions.len());
    for s in first.sessions.iter().take(3) {
        eprintln!("  {:?} {}: {} requests, ${:.2}", s.provider, s.folder, s.records, s.cost_usd);
    }
    eprintln!("pricing {:?}; first read {} ms, second {} ms", first.pricing.status, first.scan_ms, second.scan_ms);
}
