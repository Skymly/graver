use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use graver_engine::PhraseBook;
use graver_ipc::Settings;

use crate::learning::Learning;

mod shuangpin;
pub(crate) use shuangpin::Shuangpin;

#[derive(Default)]
pub(crate) struct Store {
    path: Option<PathBuf>,
    current: RwLock<(Settings, bool)>,
    phrases: RwLock<Phrases>,
    shuangpin: RwLock<Option<Shuangpin>>,
    pub learning: Learning,
    writer: Mutex<()>,
}

#[derive(Default, Clone)]
pub(crate) struct Phrases {
    pub book: Arc<PhraseBook>,
    pub revision: u64,
    pub recovered: bool,
}

fn read_phrases(path: &Path) -> io::Result<PhraseBook> {
    if fs::metadata(path)?.len() > PhraseBook::MAX_BYTES as u64 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    PhraseBook::parse(&fs::read_to_string(path)?).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn load_or_recover<T: Default>(path: &Path, read: fn(&Path) -> io::Result<T>) -> (T, bool) {
    match read(path) {
        Ok(value) => (value, false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (T::default(), false),
        Err(_) => (read(&path.with_extension("bak")).unwrap_or_default(), true),
    }
}

fn read(path: &Path) -> io::Result<Settings> {
    if fs::metadata(path)?.len() > 4096 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let settings: Settings = serde_json::from_slice(&fs::read(path)?)?;
    if settings.validate().is_err() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(settings)
}

pub(super) fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

impl Store {
    #[cfg(test)]
    pub fn configured(settings: Settings) -> Self {
        Self {
            current: RwLock::new((settings, false)),
            ..Self::default()
        }
    }

    pub fn local() -> Self {
        let Some(root) = std::env::var_os("LOCALAPPDATA") else {
            return Self::default();
        };
        Self::load(PathBuf::from(root).join("Graver/settings-v1.json"))
    }

    fn load(path: PathBuf) -> Self {
        let (mut settings, settings_recovered) = load_or_recover(&path, read);
        // An older backup cannot prove that the user still consents to learning.
        if settings_recovered {
            settings.learn = false;
        }
        let (book, recovered) =
            load_or_recover(&path.with_file_name("phrases-v1.txt"), read_phrases);
        let revision = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as u64;
        Self {
            learning: Learning::open(path.with_file_name("frequency-v1.json")),
            shuangpin: RwLock::new(shuangpin::load(&path)),
            path: Some(path),
            current: RwLock::new((settings, settings_recovered)),
            phrases: RwLock::new(Phrases {
                book: Arc::new(book),
                recovered,
                revision,
            }),
            writer: Mutex::new(()),
        }
    }

    pub fn phrases(&self) -> Phrases {
        self.phrases
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn save_phrases(&self, revision: u64, book: PhraseBook) -> io::Result<Phrases> {
        let settings = self.path.as_ref().ok_or(io::ErrorKind::Unsupported)?;
        let path = settings.with_file_name("phrases-v1.txt");
        let _guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let previous = self.phrases();
        if previous.revision != revision {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        if !previous.recovered && path.exists() {
            replace(
                &path.with_extension("bak"),
                previous.book.source().as_bytes(),
            )?;
        }
        replace(&path, book.source().as_bytes())?;
        let next = Phrases {
            book: Arc::new(book),
            revision: revision.wrapping_add(1),
            recovered: false,
        };
        *self.phrases.write().unwrap_or_else(|e| e.into_inner()) = next.clone();
        Ok(next)
    }

    pub fn snapshot(&self) -> (Settings, bool) {
        *self.current.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn save(&self, settings: Settings) -> Result<(), &'static str> {
        settings.validate()?;
        self.persist_settings(settings)
            .map_err(|_| "无法写入设置文件。")
    }

    fn persist_settings(&self, settings: Settings) -> io::Result<()> {
        let path = self.path.as_ref().ok_or(io::ErrorKind::Unsupported)?;
        // Serialize writers, not keystrokes: never hold the snapshot lock across I/O.
        let _guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let (previous, recovered) = self.snapshot();
        if !recovered && path.exists() {
            replace(
                &path.with_extension("bak"),
                &serde_json::to_vec_pretty(&previous)?,
            )?;
        }
        replace(path, &serde_json::to_vec_pretty(&settings)?)?;
        *self.current.write().unwrap_or_else(|e| e.into_inner()) = (settings, false);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_primary_recovers_previous_valid_settings() {
        let root = std::env::temp_dir().join(format!(
            "graver-settings-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("settings-v1.json");
        let store = Store::load(path.clone());
        let previous = Settings {
            page_size: 8,
            ..Default::default()
        };
        store.save(previous).unwrap();
        store.save(Settings::default()).unwrap();
        fs::write(&path, b"{").unwrap();
        let restored = Store::load(path.clone());
        assert_eq!(restored.snapshot(), (previous, true));
        restored.save(Settings::default()).unwrap();
        assert_eq!(
            Store::load(path.clone()).snapshot(),
            (Settings::default(), false)
        );
        fs::remove_file(path.with_extension("bak")).unwrap();
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
