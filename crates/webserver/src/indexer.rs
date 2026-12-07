//! Incremental, in-process project index for fast dashboard searches.
use common::discover_files;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, RwLock,
    },
    thread,
    time::{Duration, SystemTime},
};

const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_INDEX_BYTES: u64 = 256 * 1024 * 1024;
const MAX_INDEX_FILES: usize = 100_000;
const MAX_INDEX_ROOTS: usize = 2;
const DEFAULT_EXTENSIONS: &[&str] = &[
    "rs", "json", "toml", "js", "ts", "tsx", "jsx", "md", "yaml", "yml",
];

#[derive(Debug, Clone, Serialize)]
pub struct IndexStatus {
    pub root: String,
    pub state: String,
    pub files: usize,
    pub indexed_bytes: u64,
    pub symbols: usize,
    pub generation: u64,
    pub last_scan_ms: u64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndexHit {
    pub path: String,
    pub line: usize,
    pub text: String,
    pub score: u32,
    pub kind: Option<String>,
    pub symbol: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchMode {
    Text,
    Fuzzy,
    Symbols,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchRequest {
    pub root: String,
    pub query: String,
    #[serde(default)]
    pub mode: Option<SearchMode>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

fn default_limit() -> usize {
    100
}

#[derive(Debug, Clone)]
struct IndexedFile {
    modified: SystemTime,
    size: u64,
    text: String,
    symbols: Vec<Symbol>,
}

#[derive(Debug, Clone)]
struct Symbol {
    line: usize,
    kind: String,
    name: String,
    text: String,
}

#[derive(Debug, Default)]
struct Snapshot {
    files: HashMap<PathBuf, Arc<IndexedFile>>,
    indexed_bytes: u64,
    generation: u64,
    state: String,
    last_scan_ms: u64,
    last_error: Option<String>,
}

struct Job {
    root: PathBuf,
    extensions: Vec<String>,
    snapshot: RwLock<Snapshot>,
    stopped: AtomicBool,
}

#[derive(Default)]
pub struct IndexService {
    jobs: RwLock<HashMap<PathBuf, Arc<Job>>>,
}

impl IndexService {
    pub fn start(&self, root: PathBuf, extensions: Vec<String>) -> Result<IndexStatus, String> {
        let root = root.canonicalize().unwrap_or(root);
        if let Some(job) = self
            .jobs
            .read()
            .ok()
            .and_then(|jobs| jobs.get(&root).cloned())
        {
            return Ok(status(&job));
        }
        let extensions = if extensions.is_empty() {
            DEFAULT_EXTENSIONS
                .iter()
                .map(|x| (*x).to_string())
                .collect()
        } else {
            extensions
                .into_iter()
                .take(32)
                .map(|x| x.trim_start_matches('.').to_ascii_lowercase())
                .filter(|x| {
                    !x.is_empty() && x.len() <= 16 && x.bytes().all(|b| b.is_ascii_alphanumeric())
                })
                .collect()
        };
        let job = Arc::new(Job {
            root: root.clone(),
            extensions,
            snapshot: RwLock::new(Snapshot {
                state: "indexing".into(),
                ..Snapshot::default()
            }),
            stopped: AtomicBool::new(false),
        });
        let mut jobs = self
            .jobs
            .write()
            .map_err(|_| "Không truy cập được bộ lập chỉ mục.".to_string())?;
        if jobs.len() >= MAX_INDEX_ROOTS {
            return Err(format!(
                "Chỉ có thể lập chỉ mục tối đa {MAX_INDEX_ROOTS} thư mục dự án cùng lúc."
            ));
        }
        jobs.insert(root, job.clone());
        drop(jobs);
        let worker = Arc::clone(&job);
        thread::spawn(move || worker.run());
        Ok(status(&job))
    }

    pub fn status(&self, root: &Path) -> Option<IndexStatus> {
        let key = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        self.jobs.read().ok()?.get(&key).map(|job| status(job))
    }

    pub fn search(
        &self,
        root: &Path,
        query: &str,
        mode: SearchMode,
        limit: usize,
    ) -> Option<(IndexStatus, Vec<IndexHit>)> {
        let key = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let job = self.jobs.read().ok()?.get(&key).cloned()?;
        let snapshot = job.snapshot.read().ok()?;
        let mut hits = Vec::new();
        let query = query.trim();
        if query.is_empty() {
            return Some((status_from(&job, &snapshot), hits));
        }
        for (path, file) in &snapshot.files {
            match mode {
                SearchMode::Symbols => {
                    for symbol in &file.symbols {
                        if let Some(score) = fuzzy_score(query, &symbol.name) {
                            hits.push(IndexHit {
                                path: path.display().to_string(),
                                line: symbol.line,
                                text: symbol.text.clone(),
                                score,
                                kind: Some(symbol.kind.clone()),
                                symbol: Some(symbol.name.clone()),
                            });
                        }
                    }
                }
                SearchMode::Text | SearchMode::Fuzzy => {
                    for (line_no, line) in file.text.lines().enumerate() {
                        let score = if matches!(mode, SearchMode::Text) {
                            if line
                                .to_ascii_lowercase()
                                .contains(&query.to_ascii_lowercase())
                            {
                                1000
                            } else {
                                continue;
                            }
                        } else if let Some(score) = fuzzy_score(query, line) {
                            score
                        } else {
                            continue;
                        };
                        hits.push(IndexHit {
                            path: path.display().to_string(),
                            line: line_no + 1,
                            text: line.chars().take(400).collect(),
                            score,
                            kind: None,
                            symbol: None,
                        });
                    }
                }
            }
        }
        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.line.cmp(&b.line))
        });
        hits.truncate(limit.clamp(1, 500));
        Some((status_from(&job, &snapshot), hits))
    }
}

impl Drop for IndexService {
    fn drop(&mut self) {
        if let Ok(jobs) = self.jobs.read() {
            for job in jobs.values() {
                job.stopped.store(true, Ordering::Relaxed);
            }
        }
    }
}

impl Job {
    fn run(self: Arc<Self>) {
        while !self.stopped.load(Ordering::Relaxed) {
            self.scan_once();
            thread::sleep(Duration::from_secs(2));
        }
    }

    fn scan_once(&self) {
        let started = std::time::Instant::now();
        let paths = discover_files(std::slice::from_ref(&self.root), true, false);
        let previous = match self.snapshot.read() {
            Ok(value) => value.files.clone(),
            Err(_) => return,
        };
        if let Ok(mut snapshot) = self.snapshot.write() {
            snapshot.state = "indexing".into();
        }
        let mut next = HashMap::new();
        let mut indexed_bytes = 0u64;
        let mut changed = false;
        let mut error = None;
        for path in paths {
            let relative = path.strip_prefix(&self.root).unwrap_or(&path);
            if relative.components().any(|component| {
                matches!(
                    component.as_os_str().to_str(),
                    Some(".git" | "target" | "node_modules" | "vendor" | "dist")
                )
            }) {
                continue;
            }
            if next.len() >= MAX_INDEX_FILES {
                break;
            }
            let extension = path
                .extension()
                .and_then(|x| x.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !self.extensions.iter().any(|x| x == &extension) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if meta.len() > MAX_FILE_BYTES {
                continue;
            }
            if let Some(existing) = previous.get(&path) {
                if existing.size == meta.len()
                    && existing.modified == meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)
                {
                    indexed_bytes = indexed_bytes.saturating_add(existing.size);
                    next.insert(path, Arc::clone(existing));
                    continue;
                }
                changed = true;
            } else {
                changed = true;
            }
            if indexed_bytes.saturating_add(meta.len()) > MAX_INDEX_BYTES {
                continue;
            }
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let symbols = extract_symbols(&extension, &text);
                    indexed_bytes = indexed_bytes.saturating_add(meta.len());
                    next.insert(
                        path,
                        Arc::new(IndexedFile {
                            modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                            size: meta.len(),
                            text,
                            symbols,
                        }),
                    );
                }
                Err(err) => error = Some(format!("{}: {err}", path.display())),
            }
        }
        changed |= previous.keys().any(|path| !next.contains_key(path));
        let mut snapshot = match self.snapshot.write() {
            Ok(value) => value,
            Err(_) => return,
        };
        snapshot.files = next;
        if changed || snapshot.generation == 0 {
            snapshot.generation = snapshot.generation.saturating_add(1);
        }
        snapshot.state = "ready".into();
        snapshot.last_scan_ms = started.elapsed().as_millis() as u64;
        snapshot.last_error = error;
        snapshot.indexed_bytes = indexed_bytes;
    }
}

fn status(job: &Job) -> IndexStatus {
    let snapshot = job.snapshot.read().unwrap_or_else(|e| e.into_inner());
    status_from(job, &snapshot)
}
fn status_from(job: &Job, snapshot: &Snapshot) -> IndexStatus {
    IndexStatus {
        root: job.root.display().to_string(),
        state: snapshot.state.clone(),
        files: snapshot.files.len(),
        indexed_bytes: snapshot.indexed_bytes,
        symbols: snapshot.files.values().map(|x| x.symbols.len()).sum(),
        generation: snapshot.generation,
        last_scan_ms: snapshot.last_scan_ms,
        last_error: snapshot.last_error.clone(),
    }
}

fn extract_symbols(extension: &str, text: &str) -> Vec<Symbol> {
    let mut result = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if extension == "rs" {
            let tokens: Vec<_> = trimmed.split_whitespace().collect();
            for (position, kind) in tokens.iter().enumerate() {
                if ![
                    "fn", "struct", "enum", "trait", "impl", "mod", "const", "type",
                ]
                .contains(kind)
                {
                    continue;
                }
                let rest = tokens.get(position + 1).copied().unwrap_or_default();
                let name = rest.split(['<', '(', '{', ':']).next().unwrap_or_default();
                if !name.is_empty() && name != "{" {
                    result.push(Symbol {
                        line: index + 1,
                        kind: (*kind).into(),
                        name: name.into(),
                        text: line.chars().take(400).collect(),
                    });
                }
                break;
            }
        } else if extension == "json" {
            let mut rest = line;
            while let Some(start) = rest.find('"') {
                let after = &rest[start + 1..];
                let Some(end) = after.find('"') else { break };
                let name = &after[..end];
                let tail = &after[end + 1..];
                if tail.trim_start().starts_with(':') {
                    result.push(Symbol {
                        line: index + 1,
                        kind: "key".into(),
                        name: name.into(),
                        text: line.chars().take(400).collect(),
                    });
                }
                rest = tail;
            }
        }
    }
    result
}

fn fuzzy_score(query: &str, text: &str) -> Option<u32> {
    let q = query.to_ascii_lowercase();
    let t = text.to_ascii_lowercase();
    if t.contains(&q) {
        return Some(1000u32.saturating_sub((t.len().saturating_sub(q.len())) as u32));
    }
    let mut next = 0usize;
    let mut matched = 0usize;
    let mut consecutive = 0usize;
    let mut best = 0usize;
    for ch in q.chars() {
        if let Some(offset) = t[next..].find(ch) {
            let position = next + offset;
            matched += 1;
            consecutive = if position == next { consecutive + 1 } else { 1 };
            best = best.max(consecutive);
            next = position + ch.len_utf8();
        }
    }
    if matched == q.chars().count() {
        Some(500 + (best as u32 * 25).saturating_sub((t.len().saturating_sub(q.len())) as u32))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fuzzy_matches_subsequence_and_symbols() {
        assert!(fuzzy_score("cfg", "#[cfg(test)]").is_some());
        assert!(fuzzy_score("xyz", "hello").is_none());
    }
    #[test]
    fn extracts_rust_and_json_symbols() {
        let rust = extract_symbols("rs", "pub async fn hello() {}\npub(crate) struct World;");
        assert_eq!(rust[0].name, "hello");
        assert_eq!(rust[1].kind, "struct");
        let json = extract_symbols("json", "{\"name\": 1}");
        assert_eq!(json[0].name, "name");
    }

    #[test]
    fn background_index_updates_changed_files_and_searches_them() {
        let root = std::env::temp_dir().join(format!("rust-toolkit-index-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("lib.rs");
        std::fs::write(&file, "pub fn alpha() {}\n").unwrap();
        let service = IndexService::default();
        service.start(root.clone(), vec![]).unwrap();
        for _ in 0..100 {
            if service
                .status(&root)
                .is_some_and(|status| status.files == 1)
            {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let (_, hits) = service
            .search(&root, "alpha", SearchMode::Symbols, 10)
            .unwrap();
        assert_eq!(
            hits.first().and_then(|hit| hit.symbol.as_deref()),
            Some("alpha")
        );
        std::fs::write(&file, "pub fn beta() {}\n").unwrap();
        for _ in 0..150 {
            if service
                .search(&root, "beta", SearchMode::Symbols, 10)
                .is_some_and(|(_, hits)| !hits.is_empty())
            {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!service
            .search(&root, "beta", SearchMode::Symbols, 10)
            .unwrap()
            .1
            .is_empty());
        drop(service);
        thread::sleep(Duration::from_millis(2100));
        std::fs::remove_dir_all(root).unwrap();
    }
}
