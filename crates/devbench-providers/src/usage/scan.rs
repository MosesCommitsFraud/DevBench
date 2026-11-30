//! Reads the transcript files. They add up to gigabytes, so a file is read in chunks and only the
//! lines that can carry usage are parsed; what a file gave is kept, and a file that only grew is
//! read on from where the last read ended.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use memchr::memmem;

use super::records::{ScanState, TranscriptFormat, UsageRecord};

#[derive(Clone, Debug)]
pub struct TranscriptFile {
    pub path: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
}

/// Reading resumes at `resume_offset` only while the bytes just before it still hash to
/// `guard_hash`: a rewritten file is read anew.
#[derive(Clone, Debug)]
pub struct ParsePosition {
    pub resume_offset: u64,
    pub guard_length: u64,
    pub guard_hash: u32,
    pub state: ScanState,
}

#[derive(Clone, Debug)]
pub struct ParsedTranscript {
    pub records: Vec<UsageRecord>,
    /// From a last line without its newline yet; read again next time.
    pub tail_records: Vec<UsageRecord>,
    pub malformed_records: u64,
    pub position: ParsePosition,
}

const GUARD_LENGTH: u64 = 64;
const READ_CHUNK_BYTES: usize = 256 * 1024;

fn fnv1a(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn ms(time: SystemTime) -> f64 {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_secs_f64() * 1000.0,
        Err(before) => -before.duration().as_secs_f64() * 1000.0,
    }
}

/// Every .jsonl below `root` that changed since `since_ms`, and how many paths could not be read;
/// None when the folder is not there.
pub fn list_transcript_files(root: &Path, since_ms: i64) -> Option<(Vec<TranscriptFile>, u64)> {
    if !std::fs::metadata(root).ok()?.is_dir() {
        return None;
    }
    let mut failed_paths = 0;
    let mut files = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(dir) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            failed_paths += 1;
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                failed_paths += 1;
                continue;
            };
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                failed_paths += 1;
                continue;
            };
            if kind.is_dir() {
                folders.push(path);
            } else if entry.file_name().to_string_lossy().ends_with(".jsonl") {
                match std::fs::metadata(&path) {
                    Ok(stats) => {
                        let modified = stats.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                        if ms(modified) >= since_ms as f64 {
                            files.push(TranscriptFile { path, size: stats.len(), modified });
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => failed_paths += 1,
                }
            }
        }
    }
    // a stable order, so the first copy of a request is the same one on every scan
    files.sort_by(|a, b| a.path.to_string_lossy().cmp(&b.path.to_string_lossy()));
    Some((files, failed_paths))
}

fn read_at(file: &mut File, offset: u64, buffer: &mut [u8]) -> std::io::Result<usize> {
    file.seek(SeekFrom::Start(offset))?;
    let mut filled = 0;
    while filled < buffer.len() {
        let read = file.read(&mut buffer[filled..])?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(filled)
}

fn guard_matches(file: &mut File, position: &ParsePosition) -> bool {
    if position.guard_length == 0
        || position.guard_length > GUARD_LENGTH
        || position.guard_length > position.resume_offset
    {
        return false;
    }
    let mut window = vec![0; position.guard_length as usize];
    matches!(read_at(file, position.resume_offset - position.guard_length, &mut window), Ok(read) if read == window.len() && fnv1a(&window) == position.guard_hash)
}

/// The usage records of one file and whether it was read on from `resume_from`, or None when it
/// could not be read (kept apart from "empty", which would hide the file's usage until it changes).
pub fn read_transcript(
    path: &Path,
    format: TranscriptFormat,
    resume_from: Option<&ParsePosition>,
) -> Option<(ParsedTranscript, bool)> {
    let mut file = File::open(path).ok()?;
    let mut state = format.initial_state();
    let mut start = 0;
    let mut resumed = false;
    if let Some(position) = resume_from
        && position.resume_offset > 0
        && guard_matches(&mut file, position)
    {
        state = position.state.clone();
        start = position.resume_offset;
        resumed = true;
    }

    // Markers are ASCII, so they are matched in the raw bytes and no string is made of a line that cannot matter.
    let finders: Vec<memmem::Finder> =
        format.markers().iter().map(|marker| memmem::Finder::new(marker.as_bytes())).collect();
    let parse_line = |line: &[u8], state: &mut ScanState, out: &mut Vec<UsageRecord>| {
        if !finders.iter().any(|finder| finder.find(line).is_some()) {
            return;
        }
        let content = line.strip_suffix(b"\r").unwrap_or(line);
        out.extend(format.parse_line(&String::from_utf8_lossy(content), state));
    };

    let mut records = Vec::new();
    let mut resume_offset = start;
    let mut scan_offset = start;
    // the start of a line that runs past the end of a chunk
    let mut pending: Vec<u8> = Vec::new();
    let mut buffer = vec![0; READ_CHUNK_BYTES];
    loop {
        let read = read_at(&mut file, scan_offset, &mut buffer).ok()?;
        if read == 0 {
            break;
        }
        let chunk = &buffer[..read];
        let mut line_start = 0;
        while line_start < chunk.len() {
            let Some(newline) = memchr::memchr(b'\n', &chunk[line_start..]).map(|at| line_start + at) else {
                pending.extend_from_slice(&chunk[line_start..]);
                break;
            };
            if pending.is_empty() {
                parse_line(&chunk[line_start..newline], &mut state, &mut records);
            } else {
                pending.extend_from_slice(&chunk[line_start..newline]);
                parse_line(&pending, &mut state, &mut records);
                pending.clear();
            }
            line_start = newline + 1;
            resume_offset = scan_offset + line_start as u64;
        }
        scan_offset += read as u64;
    }

    // The unfinished last line is parsed against a copy of the state, so the next read can replay it.
    let committed_state = state.clone();
    let mut tail_records = Vec::new();
    let mut tail_state = state;
    if !pending.is_empty() {
        parse_line(&pending, &mut tail_state, &mut tail_records);
    }

    let guard_length = GUARD_LENGTH.min(resume_offset);
    let mut guard_hash = 0;
    if guard_length > 0 {
        let mut window = vec![0; guard_length as usize];
        read_at(&mut file, resume_offset - guard_length, &mut window).ok()?;
        guard_hash = fnv1a(&window);
    }
    Some((
        ParsedTranscript {
            records,
            tail_records,
            malformed_records: format.malformed_records(&tail_state),
            position: ParsePosition { resume_offset, guard_length, guard_hash, state: committed_state },
        },
        resumed,
    ))
}

#[derive(Debug)]
pub struct CachedFile {
    pub size: u64,
    pub modified: SystemTime,
    pub parsed: ParsedTranscript,
}

/// What each file gave when it was last read, for as long as devbenchd runs.
#[derive(Default)]
pub struct TranscriptCache {
    files: HashMap<PathBuf, Arc<CachedFile>>,
}

impl TranscriptCache {
    /// What the cache holds for a file that has not changed since.
    pub fn unchanged(&self, file: &TranscriptFile) -> Option<Arc<CachedFile>> {
        self.files
            .get(&file.path)
            .filter(|cached| cached.size == file.size && cached.modified == file.modified)
            .cloned()
    }

    pub fn get(&self, path: &Path) -> Option<Arc<CachedFile>> {
        self.files.get(path).cloned()
    }

    pub fn store(&mut self, path: PathBuf, entry: Arc<CachedFile>) {
        self.files.insert(path, entry);
    }
}

/// Reads a file that changed: one that grew is read on from the last full line, anything else from
/// the start. Kept apart from the cache, so files are read in parallel.
pub fn read_changed(
    file: &TranscriptFile,
    format: TranscriptFormat,
    cached: Option<&CachedFile>,
) -> Option<Arc<CachedFile>> {
    let resume =
        cached.filter(|cached| file.size >= cached.parsed.position.resume_offset).map(|cached| &cached.parsed.position);
    let (parsed, resumed) = read_transcript(&file.path, format, resume)?;
    let records = match cached {
        Some(cached) if resumed => {
            let mut records = cached.parsed.records.clone();
            records.extend(parsed.records);
            records
        }
        _ => parsed.records,
    };
    Some(Arc::new(CachedFile {
        size: file.size,
        modified: file.modified,
        parsed: ParsedTranscript { records, ..parsed },
    }))
}
