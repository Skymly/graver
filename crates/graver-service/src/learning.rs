use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
};

use graver_engine::Frequencies;

use crate::settings::replace;

const MAX_WORDS: usize = 4096;
const MAX_FILE_BYTES: usize = 512 * 1024;

#[derive(Default)]
struct State {
    counts: Arc<Frequencies>,
    // Sessions consume their undo once. Only a word's current lifetime can
    // be decremented; tokens are never persisted or recycled after a clear.
    lifetimes: BTreeMap<String, u64>,
    last_token: u64,
    dirty: bool,
    invalid: bool,
}

impl State {
    fn remove(&mut self, word: &str) {
        Arc::make_mut(&mut self.counts).remove(word);
        self.lifetimes.remove(word);
    }

    fn changed(&mut self, writer: &mpsc::SyncSender<Write>) {
        self.dirty = true;
        let _ = writer.try_send(Write {
            change: Change::Flush,
            reply: None,
        });
    }
}

enum Change {
    Flush,
    Clear,
    Delete(String),
}

struct Write {
    change: Change,
    reply: Option<mpsc::Sender<io::Result<usize>>>,
}

#[derive(Default)]
pub(crate) struct Learning {
    state: Arc<Mutex<State>>,
    writer: Option<mpsc::SyncSender<Write>>,
}

fn valid_word(word: &str) -> bool {
    !word.is_empty() && word.len() <= 48 && !word.chars().any(char::is_control)
}

fn load(path: &Path) -> io::Result<Frequencies> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let counts: Frequencies = serde_json::from_slice(&bytes)?;
    if counts.len() > MAX_WORDS
        || counts
            .iter()
            .any(|(word, count)| *count == 0 || !valid_word(word))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(counts)
}

impl Learning {
    pub fn open(path: PathBuf) -> Self {
        let mut initial = State::default();
        match load(&path) {
            Ok(counts) => initial.counts = Arc::new(counts),
            Err(e) => initial.invalid = e.kind() != io::ErrorKind::NotFound,
        }
        let state = Arc::new(Mutex::new(initial));
        let worker = Arc::clone(&state);
        // At most one pending wakeup. A slow disk must not block the key reply.
        let (writer, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            while let Ok(Write { change, reply }) = rx.recv() {
                let result = persist(&path, &worker, change);
                if let Some(reply) = reply {
                    let _ = reply.send(result);
                }
            }
        });
        Self {
            state,
            writer: Some(writer),
        }
    }

    pub fn snapshot(&self) -> Arc<Frequencies> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .counts
            .clone()
    }

    pub fn record(&self, word: String) -> Option<u64> {
        let writer = self.writer.as_ref()?;
        if !valid_word(&word) {
            return None;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.invalid {
            return None;
        }
        let score = state
            .counts
            .get(&word)
            .copied()
            .unwrap_or_default()
            .checked_add(1)?;
        let token = if let Some(&token) = state.lifetimes.get(&word) {
            token
        } else {
            let token = state.last_token.checked_add(1)?;
            state.last_token = token;
            state.lifetimes.insert(word.clone(), token);
            token
        };
        if score == 1
            && state.counts.len() == MAX_WORDS
            && let Some((least, _)) = state.counts.iter().min_by_key(|(_, count)| **count)
        {
            let least = least.clone();
            state.remove(&least);
        }
        Arc::make_mut(&mut state.counts).insert(word, score);
        state.changed(writer);
        Some(token)
    }

    pub fn undo(&self, word: &str, token: u64) -> bool {
        let Some(writer) = &self.writer else {
            return false;
        };
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.invalid || state.lifetimes.get(word) != Some(&token) {
            return false;
        }
        let Some(count) = Arc::make_mut(&mut state.counts).get_mut(word) else {
            return false;
        };
        if *count == 1 {
            state.remove(word);
        } else {
            *count -= 1;
        }
        state.changed(writer);
        true
    }

    /// UI reads are durability barriers; a successful clear covers all older writes.
    pub fn check(&self, clear: bool) -> io::Result<usize> {
        self.request(if clear { Change::Clear } else { Change::Flush })
    }

    pub fn delete(&self, word: &str) -> io::Result<()> {
        if !valid_word(word) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.request(Change::Delete(word.to_owned())).map(|_| ())
    }

    fn request(&self, change: Change) -> io::Result<usize> {
        let writer = self.writer.as_ref().ok_or(io::ErrorKind::Unsupported)?;
        let (reply, result) = mpsc::channel();
        writer
            .send(Write {
                change,
                reply: Some(reply),
            })
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        result.recv().map_err(|_| io::ErrorKind::BrokenPipe)?
    }
}

fn persist(path: &Path, state: &Mutex<State>, change: Change) -> io::Result<usize> {
    if matches!(change, Change::Clear) {
        // The single writer orders this replacement with flushes. Do not hold
        // the keystroke lock during disk I/O or publish a failed clear.
        fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        replace(path, b"{}")?;
        let mut current = state.lock().unwrap_or_else(|e| e.into_inner());
        *current = State {
            last_token: current.last_token,
            ..State::default()
        };
        return Ok(0);
    }
    let delete = match &change {
        Change::Delete(word) => Some(word.as_str()),
        _ => None,
    };
    let snapshot = {
        let state = state.lock().unwrap_or_else(|e| e.into_inner());
        if state.invalid {
            return Err(io::ErrorKind::InvalidData.into());
        } else if !state.dirty && !delete.is_some_and(|word| state.counts.contains_key(word)) {
            return Ok(state.counts.len());
        }
        state.counts.clone()
    };
    let mut persisted = snapshot.clone();
    if let Some(word) = delete {
        Arc::make_mut(&mut persisted).remove(word);
    }
    fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    replace(path, &serde_json::to_vec(persisted.as_ref())?)?;
    let count = persisted.len();
    let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
    if Arc::ptr_eq(&state.counts, &snapshot) {
        state.counts = persisted;
        state.dirty = false;
    }
    if let Some(word) = delete {
        // Never replace a newer map with the snapshot written to disk. Keys
        // learned or undone during I/O will be flushed by their queued wakeup.
        state.remove(word);
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::TestDir;
    use std::sync::Barrier;

    #[test]
    fn undo_subtracts_one_learning_and_persists_removal_at_zero() {
        let dir = TestDir::new();
        let path = dir.0.join("frequency-v1.json");
        let learning = Learning::open(path.clone());
        let first = learning.record("word".into()).unwrap();
        let second = learning.record("word".into()).unwrap();
        let retained = learning.snapshot();
        assert_eq!(retained["word"], 2);
        let other = learning.record("other".into()).unwrap();
        assert!(!learning.undo("word", other));
        assert!(learning.undo("word", first));
        assert_eq!(learning.snapshot()["word"], 1);
        assert_eq!(retained["word"], 2);
        assert_eq!(learning.check(false).unwrap(), 2);
        assert_eq!(load(&path).unwrap()["word"], 1);

        assert!(learning.undo("word", second));
        assert!(!learning.undo("word", second));
        assert_eq!(learning.check(false).unwrap(), 1);
        assert_eq!(
            load(&path).unwrap(),
            Frequencies::from([("other".into(), 1)])
        );
        let new = learning.record("word".into()).unwrap();
        assert_ne!(new, first);
        assert!(!learning.undo("word", first));
        assert_eq!(learning.check(false).unwrap(), 2);
    }

    #[test]
    fn delete_and_clear_invalidate_prior_sessions_but_preserve_other_words() {
        let dir = TestDir::new();
        let path = dir.0.join("frequency-v1.json");
        let learning = Learning::open(path.clone());
        let token = learning.record("delete".into()).unwrap();
        let kept = learning.record("keep".into()).unwrap();
        learning.record("keep".into()).unwrap();
        let snapshot = learning.snapshot();
        learning.delete("delete").unwrap();
        assert_eq!(snapshot["delete"], 1);
        assert!(!learning.snapshot().contains_key("delete"));
        assert_eq!(
            load(&path).unwrap(),
            Frequencies::from([("keep".into(), 2)])
        );
        learning.delete("delete").unwrap();
        assert!(learning.undo("keep", kept));
        let another = learning.record("delete".into()).unwrap();
        assert_ne!(another, token);
        assert!(!learning.undo("delete", token));
        assert_eq!(learning.check(true).unwrap(), 0);
        assert!(load(&path).unwrap().is_empty());
        let new = learning.record("delete".into()).unwrap();
        assert_ne!(new, token);
        assert_ne!(new, another);
        assert!(!learning.undo("delete", token));
        assert!(!learning.undo("delete", another));
        assert_eq!(learning.check(false).unwrap(), 1);
        assert_eq!(load(&path).unwrap()["delete"], 1);
        assert!(!path.with_extension("bak").exists());
    }

    #[test]
    fn delete_never_rolls_back_concurrent_learning_or_undo() {
        let dir = TestDir::new();
        let path = dir.0.join("frequency-v1.json");
        let learning = Learning::open(path.clone());
        learning.record("delete".into()).unwrap();
        let undo = learning.record("undo".into()).unwrap();
        let barrier = Barrier::new(2);
        thread::scope(|scope| {
            scope.spawn(|| {
                barrier.wait();
                learning.delete("delete").unwrap();
            });
            barrier.wait();
            for _ in 0..100 {
                learning.record("keep".into()).unwrap();
            }
            assert!(learning.undo("undo", undo));
        });
        let expected = Frequencies::from([("keep".into(), 100)]);
        assert_eq!(*learning.snapshot(), expected);
        assert_eq!(learning.check(false).unwrap(), 1);
        assert_eq!(load(&path).unwrap(), expected);
    }

    #[test]
    fn a_rejected_delete_preserves_counts_and_the_undo_token() {
        let dir = TestDir::new();
        let path = dir.0.join("frequency-v1.json");
        let learning = Learning::open(path.clone());
        let undo = learning.record("a".into()).unwrap();
        learning.record("b".into()).unwrap();
        assert_eq!(learning.check(false).unwrap(), 2);
        let before = learning.snapshot();
        let saved = dir.0.join("saved");
        fs::rename(&path, &saved).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(learning.delete("a").is_err());
        assert_eq!(learning.snapshot(), before);
        fs::remove_dir(&path).unwrap();
        fs::rename(saved, &path).unwrap();
        assert!(learning.undo("a", undo));
        assert_eq!(learning.check(false).unwrap(), 1);
        assert_eq!(load(&path).unwrap(), Frequencies::from([("b".into(), 1)]));
    }

    #[test]
    fn corrupted_storage_is_untouched_until_explicit_clear() {
        let dir = TestDir::new();
        let path = dir.0.join("frequency-v1.json");
        let broken = br#"{"word":0}"#;
        fs::write(&path, broken).unwrap();
        let learning = Learning::open(path.clone());
        assert_eq!(learning.record("word".into()), None);
        assert!(!learning.undo("word", 1));
        assert_eq!(
            learning.delete("word").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(learning.check(false).is_err());
        assert_eq!(fs::read(&path).unwrap(), broken);
        assert_eq!(learning.check(true).unwrap(), 0);
        assert!(learning.record("word".into()).is_some());
        assert_eq!(learning.check(false).unwrap(), 1);
        assert_eq!(load(&path).unwrap()["word"], 1);
    }

    #[test]
    fn saturated_scores_never_issue_an_undo_for_a_missing_increment() {
        let dir = TestDir::new();
        let path = dir.0.join("frequency-v1.json");
        fs::write(&path, br#"{"full":4294967295,"last":4294967294}"#).unwrap();
        let learning = Learning::open(path.clone());
        assert_eq!(learning.record("full".into()), None);
        let token = learning.record("last".into()).unwrap();
        assert_eq!(learning.snapshot()["last"], u32::MAX);
        assert_eq!(learning.record("last".into()), None);
        assert!(learning.undo("last", token));
        assert_eq!(learning.check(false).unwrap(), 2);
        let persisted = load(&path).unwrap();
        assert_eq!(persisted["last"], u32::MAX - 1);
        assert_eq!(persisted["full"], u32::MAX);
    }

    #[test]
    fn eviction_ends_the_old_word_lifetime() {
        let dir = TestDir::new();
        let path = dir.0.join("frequency-v1.json");
        let existing: Frequencies = (1..MAX_WORDS).map(|i| (i.to_string(), 2)).collect();
        fs::write(&path, serde_json::to_vec(&existing).unwrap()).unwrap();
        let learning = Learning::open(path.clone());
        let original = learning.record("old".into()).unwrap();
        learning.record("new".into()).unwrap();
        assert!(!learning.snapshot().contains_key("old"));
        let next = learning.record("old".into()).unwrap();
        assert_ne!(next, original);
        assert!(!learning.undo("old", original));
        assert_eq!(learning.check(false).unwrap(), MAX_WORDS);
        assert_eq!(load(&path).unwrap()["old"], 1);
    }

    #[test]
    fn failed_clear_preserves_counts_and_recovery_state_until_replace_succeeds() {
        let root = std::env::temp_dir().join(format!("Graver.clear.{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("learning.json");
        fs::create_dir(&path).unwrap(); // A directory cannot be replaced by the file.
        let state = Mutex::new(State {
            counts: Arc::new(Frequencies::from([("word".into(), 3)])),
            dirty: true,
            invalid: true,
            ..State::default()
        });
        let failed = persist(&path, &state, Change::Clear);
        fs::remove_dir(&path).unwrap();
        assert!(failed.is_err());
        {
            let current = state.lock().unwrap();
            assert_eq!(current.counts.get("word"), Some(&3));
            assert!(current.invalid && current.dirty);
        }
        assert_eq!(persist(&path, &state, Change::Clear).unwrap(), 0);
        assert!(load(&path).unwrap().is_empty());
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
        let current = state.lock().unwrap();
        assert!(current.counts.is_empty() && !current.invalid && !current.dirty);
    }
}
