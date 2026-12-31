use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::Path;
use std::sync::Arc;

use graver_engine::PinnedWords;
use graver_ipc::{PinnedEntry, valid_pins};
use serde::{Deserialize, Serialize, de};

use super::{Store, replace};

const FILE_NAME: &str = "pinned-v1.json";
const MAX_FILE_BYTES: usize = 384 * 1024;

#[derive(Debug, Default, Clone)]
pub(crate) struct Pinned {
    pub revision: u64,
    pub recovered: bool,
    pub entries: Arc<Vec<PinnedEntry>>,
    pub book: Arc<PinnedWords>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PinnedFile<T> {
    schema_version: u32,
    revision: u64,
    entries: T,
}

// Derived structs also accept positional arrays. Require named fields for both
// the document and each entry, keeping serde's duplicate-field checks intact.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Named<T>(std::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> de::Visitor<'de> for Named<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<M: de::MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }

        deserializer.deserialize_map(Named(std::marker::PhantomData))
    }
}

impl Pinned {
    fn new(revision: u64, entries: Vec<PinnedEntry>) -> Self {
        let mut book = PinnedWords::new();
        for entry in &entries {
            book.entry(entry.code.clone())
                .or_default()
                .push(entry.word.clone());
        }
        Self {
            revision,
            recovered: false,
            entries: Arc::new(entries),
            book: Arc::new(book),
        }
    }

    fn encode(&self) -> io::Result<Vec<u8>> {
        let bytes = serde_json::to_vec_pretty(&PinnedFile {
            schema_version: 1,
            revision: self.revision,
            entries: self.entries.as_slice(),
        })?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err(ErrorKind::InvalidInput.into());
        }
        Ok(bytes)
    }
}

fn read(path: &Path) -> io::Result<Pinned> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    let Object(file): Object<PinnedFile<Vec<Object<PinnedEntry>>>> =
        serde_json::from_slice(&bytes)?;
    let entries: Vec<_> = file
        .entries
        .into_iter()
        .map(|Object(entry)| entry)
        .collect();
    if file.schema_version != 1 || !valid_pins(&entries) {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(Pinned::new(file.revision, entries))
}

pub(super) fn load(settings: &Path) -> Pinned {
    let path = settings.with_file_name(FILE_NAME);
    let primary = match read(&path) {
        Ok(snapshot) => return snapshot,
        Err(e) => e.kind(),
    };
    let backup = match read(&path.with_extension("bak")) {
        Ok(snapshot) => snapshot,
        Err(e) if primary == ErrorKind::NotFound && e.kind() == ErrorKind::NotFound => {
            return Pinned::default();
        }
        Err(_) => Pinned::default(),
    };
    Pinned {
        recovered: true,
        ..backup
    }
}

impl Store {
    pub fn pinned(&self) -> Pinned {
        self.pinned
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn save_pinned(&self, revision: u64, entries: Vec<PinnedEntry>) -> io::Result<Pinned> {
        if !valid_pins(&entries) {
            return Err(ErrorKind::InvalidInput.into());
        }
        let _guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let previous = self.pinned();
        if revision != previous.revision {
            return Err(ErrorKind::WouldBlock.into());
        }
        let path = self
            .path
            .as_ref()
            .ok_or(ErrorKind::Unsupported)?
            .with_file_name(FILE_NAME);
        let next = Pinned::new(
            revision.checked_add(1).ok_or(ErrorKind::InvalidData)?,
            entries,
        );
        let bytes = next.encode()?;
        fs::create_dir_all(path.parent().ok_or(ErrorKind::InvalidInput)?)?;
        if !previous.recovered && path.try_exists()? {
            replace(&path.with_extension("bak"), &previous.encode()?)?;
        }
        replace(&path, &bytes)?;
        *self.pinned.write().unwrap_or_else(|e| e.into_inner()) = next.clone();
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::TestDir;
    use std::{sync::Barrier, thread};

    fn entry(code: &str, word: &str) -> PinnedEntry {
        PinnedEntry {
            code: code.into(),
            word: word.into(),
        }
    }

    #[test]
    fn order_and_revision_survive_restart_and_recovery_keeps_the_valid_backup() {
        let dir = TestDir::new();
        let open = || Store::load(dir.0.join("settings-v1.json"));
        let path = dir.0.join("pinned-v1.json");
        let backup = dir.0.join("pinned-v1.bak");
        let store = open();
        let initial = store.pinned();
        assert_eq!(initial.revision, 0);
        assert!(initial.entries.is_empty() && initial.book.is_empty() && !initial.recovered);
        assert!(!path.exists());
        let entries = vec![
            entry("shi", "third"),
            entry("ni", "first"),
            entry("shi", "first"),
        ];
        let first = store.save_pinned(0, entries.clone()).unwrap();
        assert_eq!(first.revision, 1);
        assert_eq!(first.book["shi"], ["third", "first"]);
        let good = fs::read(&path).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&good).unwrap(),
            serde_json::json!({"schema_version":1, "revision":1, "entries":entries})
        );
        let reordered = vec![entries[2].clone(), entries[0].clone()];
        let next = store.save_pinned(1, reordered.clone()).unwrap();
        let restored = open().pinned();
        assert_eq!(restored.revision, 2);
        assert_eq!(*restored.entries, reordered);
        assert_eq!(restored.book["shi"], ["first", "third"]);
        assert!(!restored.book.contains_key("ni"));
        assert_eq!(fs::read(&backup).unwrap(), good);

        fs::write(&path, b"{").unwrap();
        assert_eq!(store.pinned().entries, next.entries);
        let recovered = open();
        let state = recovered.pinned();
        assert!(state.recovered);
        assert_eq!(state.revision, 1);
        assert_eq!(*state.entries, entries);
        assert_eq!(state.book, first.book);
        assert_eq!(
            recovered.save_pinned(2, vec![]).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        assert!(!recovered.save_pinned(1, vec![]).unwrap().recovered);
        assert!(open().pinned().book.is_empty());
        assert_eq!(fs::read(&backup).unwrap(), good);
        fs::remove_file(&path).unwrap();
        assert_eq!(open().pinned().book, first.book);
        fs::write(&backup, b"!").unwrap();
        let fallback = open().pinned();
        assert!(fallback.recovered && fallback.entries.is_empty());
        assert_eq!(fallback.revision, 0);
    }

    #[test]
    fn invalid_entries_and_failed_replacements_never_publish() {
        let dir = TestDir::new();
        let path = dir.0.join(FILE_NAME);
        let backup = path.with_extension("bak");
        let store = Store::load(dir.0.join("settings-v1.json"));
        let item = entry("ni", "first");
        let first = store.save_pinned(0, vec![item.clone()]).unwrap();
        let good = fs::read(&path).unwrap();
        let unchanged = || {
            let current = store.pinned();
            assert_eq!(current.revision, first.revision);
            assert_eq!(current.entries, first.entries);
            assert_eq!(current.book, first.book);
        };
        for invalid in [
            vec![item.clone(), item],
            vec![entry("a", &"\u{20000}".repeat(17))],
            vec![entry(&"a".repeat(65), "x")],
            (0..1025).map(|i| entry("a", &i.to_string())).collect(),
        ] {
            assert_eq!(
                store.save_pinned(1, invalid).unwrap_err().kind(),
                ErrorKind::InvalidInput
            );
            unchanged();
        }
        assert!(!backup.exists());
        fs::create_dir(&backup).unwrap();
        assert!(store.save_pinned(1, vec![]).is_err());
        unchanged();
        assert_eq!(fs::read(&path).unwrap(), good);
        fs::remove_dir(&backup).unwrap();
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(store.save_pinned(1, vec![]).is_err());
        unchanged();
        assert_eq!(fs::read(&backup).unwrap(), good);
    }

    #[test]
    fn concurrent_saves_have_one_winner_and_one_stale_revision() {
        let dir = TestDir::new();
        let store = Store::load(dir.0.join("settings-v1.json"));
        let barrier = Barrier::new(2);
        let save = |word| {
            let revision = store.pinned().revision;
            barrier.wait();
            store.save_pinned(revision, vec![entry("shi", word)])
        };
        let (a, b) = thread::scope(|scope| {
            let other = scope.spawn(|| save("first"));
            let result = save("second");
            (other.join().unwrap(), result)
        });
        let winner = match (a, b) {
            (Ok(saved), Err(e)) | (Err(e), Ok(saved)) if e.kind() == ErrorKind::WouldBlock => saved,
            _ => panic!("expected one save and one conflict"),
        };
        let disk = read(&dir.0.join(FILE_NAME)).unwrap();
        assert_eq!(disk.revision, 1);
        assert_eq!(disk.entries, winner.entries);
        assert_eq!(disk.book, store.pinned().book);
    }

    #[test]
    fn strict_pinned_schema_and_bounds_apply_before_replacing_a_version() {
        let dir = TestDir::new();
        let path = dir.0.join(FILE_NAME);
        for invalid in [
            r#"[1,1,[]]"#,
            r#"{"schema_version":2,"revision":1,"entries":[]}"#,
            r#"{"schema_version":1,"entries":[]}"#,
            r#"{"schema_version":1,"revision":1,"revision":2,"entries":[]}"#,
            r#"{"schema_version":1,"revision":1,"entries":[],"extra":1}"#,
            r#"{"schema_version":1,"revision":1,"entries":[["a","x"]]}"#,
            r#"{"schema_version":1,"revision":1,"entries":[{"code":"a","word":"x","extra":1}]}"#,
            r#"{"schema_version":1,"revision":1,"entries":[{"code":"a","word":"x","word":"y"}]}"#,
            r#"{"schema_version":1,"revision":1,"entries":[{"code":"a","word":"x"},{"code":"a","word":"x"}]}"#,
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(read(&path).is_err(), "{invalid}");
        }
        let code = "a".repeat(64);
        let entries = (0..1024)
            .map(|i| entry(&code, &format!("{:04}{}", i, "\u{4e00}".repeat(28))))
            .collect();
        let mut bytes = Pinned::new(u64::MAX, entries).encode().unwrap();
        bytes.resize(MAX_FILE_BYTES, b' ');
        fs::write(&path, &bytes).unwrap();
        let store = Store::load(dir.0.join("settings-v1.json"));
        assert_eq!(store.pinned().entries.len(), 1024);
        assert_eq!(store.pinned().revision, u64::MAX);
        assert!(store.save_pinned(u64::MAX, vec![]).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        bytes.push(b' ');
        fs::write(&path, bytes).unwrap();
        assert!(read(&path).is_err());
    }
}
