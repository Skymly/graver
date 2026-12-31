use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
};

use graver_engine::Frequencies;

use crate::settings::replace;

const MAX_WORDS: usize = 4096;

#[derive(Default)]
struct State {
    counts: Arc<Frequencies>,
    dirty: bool,
    invalid: bool,
}

enum Write {
    Flush,
    Check {
        clear: bool,
        reply: mpsc::Sender<io::Result<usize>>,
    },
}

#[derive(Default)]
pub(crate) struct Learning {
    state: Arc<Mutex<State>>,
    writer: Option<mpsc::SyncSender<Write>>,
}

fn load(path: &Path) -> io::Result<Frequencies> {
    if fs::metadata(path)?.len() > 512 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let counts: Frequencies = serde_json::from_slice(&fs::read(path)?)?;
    if counts.len() > MAX_WORDS
        || counts.iter().any(|(word, count)| {
            *count == 0 || word.is_empty() || word.len() > 48 || word.chars().any(char::is_control)
        })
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
            while let Ok(request) = rx.recv() {
                let clear = matches!(request, Write::Check { clear: true, .. });
                let result = persist(&path, &worker, clear);
                if let Write::Check { reply, .. } = request {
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

    pub fn record(&self, word: String) {
        let Some(writer) = &self.writer else { return };
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.invalid {
            return;
        }
        let counts = Arc::make_mut(&mut state.counts);
        if counts.len() == MAX_WORDS
            && !counts.contains_key(&word)
            && let Some((least, _)) = counts.iter().min_by_key(|(_, count)| **count)
        {
            counts.remove(&least.clone());
        }
        let score = counts.entry(word).or_default();
        *score = score.saturating_add(1);
        state.dirty = true;
        let _ = writer.try_send(Write::Flush);
    }

    /// UI reads are durability barriers; a successful clear covers all older writes.
    pub fn check(&self, clear: bool) -> io::Result<usize> {
        let writer = self.writer.as_ref().ok_or(io::ErrorKind::Unsupported)?;
        let (reply, result) = mpsc::channel();
        writer
            .send(Write::Check { clear, reply })
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        result.recv().map_err(|_| io::ErrorKind::BrokenPipe)?
    }
}

fn persist(path: &Path, state: &Mutex<State>, clear: bool) -> io::Result<usize> {
    let snapshot = {
        let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
        if clear {
            *state = State {
                dirty: true,
                ..Default::default()
            };
        } else if state.invalid {
            return Err(io::ErrorKind::InvalidData.into());
        } else if !state.dirty {
            return Ok(state.counts.len());
        }
        state.counts.clone()
    };
    fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    replace(path, &serde_json::to_vec(snapshot.as_ref())?)?;
    let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
    if Arc::ptr_eq(&state.counts, &snapshot) {
        state.dirty = false;
    }
    Ok(snapshot.len())
}
