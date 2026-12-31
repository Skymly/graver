use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use graver_engine::{ShuangpinScheme, shuangpin::MAX_SOURCE_BYTES};
use serde::{Deserialize, Serialize};

use super::{Store, replace};

const FILE_NAME: &str = "shuangpin-v1.json";
const MAX_FILE_BYTES: usize = 128 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ShuangpinFile {
    schema_version: u32,
    source: String,
    revision: u64,
}

#[derive(Clone)]
pub(crate) struct Shuangpin {
    pub scheme: Arc<ShuangpinScheme>,
    pub revision: u64,
    pub recovered: bool,
}

impl Default for Shuangpin {
    fn default() -> Self {
        // Copy the layout, not the preset identity or its word aliases.
        static TEMPLATE: LazyLock<Arc<ShuangpinScheme>> = LazyLock::new(|| {
            let preset = ShuangpinScheme::preset("xiaohe").expect("built-in xiaohe scheme");
            Arc::new(ShuangpinScheme::parse(&preset.source()).expect("valid xiaohe template"))
        });
        Self {
            scheme: Arc::clone(&TEMPLATE),
            revision: 0,
            recovered: false,
        }
    }
}

impl Shuangpin {
    fn encode(&self) -> io::Result<Vec<u8>> {
        let source = self.scheme.source();
        if source.len() > MAX_SOURCE_BYTES {
            return Err(ErrorKind::InvalidInput.into());
        }
        let bytes = serde_json::to_vec_pretty(&ShuangpinFile {
            schema_version: 1,
            source,
            revision: self.revision,
        })?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err(ErrorKind::InvalidInput.into());
        }
        Ok(bytes)
    }
}

fn read(path: &Path) -> io::Result<Shuangpin> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    // A derived struct also accepts positional arrays. Require a named object.
    if bytes.len() > MAX_FILE_BYTES || !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(ErrorKind::InvalidData.into());
    }
    let file: ShuangpinFile = serde_json::from_slice(&bytes)?;
    if file.schema_version != 1 || file.source.len() > MAX_SOURCE_BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    let scheme = ShuangpinScheme::parse(&file.source).map_err(|_| ErrorKind::InvalidData)?;
    Ok(Shuangpin {
        scheme: Arc::new(scheme),
        revision: file.revision,
        recovered: false,
    })
}

pub(super) fn load(settings: &Path) -> Option<Shuangpin> {
    let path = settings.with_file_name(FILE_NAME);
    let primary = match read(&path) {
        Ok(snapshot) => return Some(snapshot),
        Err(e) => e.kind(),
    };
    let backup = match read(&path.with_extension("bak")) {
        Ok(snapshot) => snapshot,
        Err(e) if primary == ErrorKind::NotFound && e.kind() == ErrorKind::NotFound => return None,
        Err(_) => Shuangpin::default(),
    };
    Some(Shuangpin {
        recovered: true,
        ..backup
    })
}

impl Store {
    pub fn shuangpin(&self) -> Shuangpin {
        // Keep the built-in template lazy, especially for per-request stdio stores.
        let saved = self
            .shuangpin
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        saved.unwrap_or_default()
    }

    pub fn save_shuangpin(
        &self,
        revision: u64,
        scheme: Arc<ShuangpinScheme>,
    ) -> io::Result<Shuangpin> {
        let _guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let previous = self.shuangpin();
        if revision != previous.revision {
            return Err(ErrorKind::WouldBlock.into());
        }
        let settings = self.path.as_ref().ok_or(ErrorKind::Unsupported)?;
        let path = settings.with_file_name(FILE_NAME);
        let next = Shuangpin {
            scheme,
            revision: revision.checked_add(1).ok_or(ErrorKind::InvalidData)?,
            recovered: false,
        };
        let bytes = next.encode()?;
        fs::create_dir_all(path.parent().ok_or(ErrorKind::InvalidInput)?)?;
        if !previous.recovered && path.try_exists()? {
            replace(&path.with_extension("bak"), &previous.encode()?)?;
        }
        replace(&path, &bytes)?;
        *self.shuangpin.write().unwrap_or_else(|e| e.into_inner()) = Some(next.clone());
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };
    use std::thread;

    struct TestFile(PathBuf);

    impl TestFile {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "Graver.shuangpin.{}.{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            Self(root.join("shuangpin-v1.json"))
        }

        fn open(&self) -> Store {
            Store::load(self.0.with_file_name("settings-v1.json"))
        }
    }

    impl Drop for TestFile {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    fn custom(comment: &str) -> Arc<ShuangpinScheme> {
        let template = ShuangpinScheme::preset("xiaohe").unwrap();
        let source = format!("# {comment}\r\n{}", template.source());
        Arc::new(ShuangpinScheme::parse(&source).unwrap())
    }

    #[test]
    fn first_run_uses_xiaohe_and_restart_preserves_source_and_revision() {
        let file = TestFile::new();
        let store = file.open();
        let initial = store.shuangpin();
        assert_eq!(initial.scheme.id, "custom");
        assert_eq!(
            initial.scheme.source(),
            ShuangpinScheme::preset("xiaohe").unwrap().source()
        );
        assert_eq!(initial.revision, 0);
        assert!(!initial.recovered);
        assert!(Arc::ptr_eq(
            &initial.scheme,
            &Store::default().shuangpin().scheme
        ));
        assert!(!file.0.exists());

        let scheme = custom("first");
        let saved = store.save_shuangpin(0, scheme.clone()).unwrap();
        assert_eq!(saved.revision, 1);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&fs::read(&file.0).unwrap()).unwrap(),
            serde_json::json!({"schema_version": 1, "source": scheme.source(), "revision": 1})
        );
        let reopened = file.open();
        assert!(
            matches!(reopened.save_shuangpin(0, initial.scheme), Err(e) if e.kind() == ErrorKind::WouldBlock)
        );
        let current = reopened.shuangpin();
        assert_eq!(current.scheme.source(), scheme.source());
        assert_eq!(current.revision, saved.revision);
        assert!(!current.recovered);
        assert!(!file.0.with_extension("bak").exists());
    }

    #[test]
    fn corrupt_files_recover_without_overwriting_the_last_good_backup() {
        let file = TestFile::new();
        let backup = file.0.with_extension("bak");
        let store = file.open();
        let first = store.save_shuangpin(0, custom("first")).unwrap();
        let good = fs::read(&file.0).unwrap();
        let second = store
            .save_shuangpin(first.revision, custom("second"))
            .unwrap();
        assert_eq!(fs::read(&backup).unwrap(), good);
        fs::write(&file.0, b"{").unwrap();
        assert!(Arc::ptr_eq(&store.shuangpin().scheme, &second.scheme));

        let reopened = file.open();
        let recovered = reopened.shuangpin();
        assert!(recovered.recovered);
        assert_eq!(recovered.revision, first.revision);
        assert_eq!(recovered.scheme.source(), first.scheme.source());
        let repaired = reopened
            .save_shuangpin(recovered.revision, custom("repair"))
            .unwrap();
        assert!(!repaired.recovered);
        assert_eq!(fs::read(&backup).unwrap(), good);
        assert_eq!(
            file.open().shuangpin().scheme.source(),
            repaired.scheme.source()
        );

        fs::remove_file(&file.0).unwrap();
        assert_eq!(file.open().shuangpin().revision, first.revision);
        fs::write(&file.0, b"{}").unwrap();
        fs::write(&backup, b"!").unwrap();
        let fallback = file.open().shuangpin();
        assert!(fallback.recovered);
        assert_eq!(fallback.revision, 0);
        assert_eq!(
            fallback.scheme.source(),
            ShuangpinScheme::preset("xiaohe").unwrap().source()
        );
    }

    #[test]
    fn failed_backup_or_primary_replace_does_not_publish_or_advance() {
        let file = TestFile::new();
        let backup = file.0.with_extension("bak");
        let store = file.open();
        let previous = store.save_shuangpin(0, custom("old")).unwrap();
        let bytes = fs::read(&file.0).unwrap();
        let rejected = || {
            assert!(
                store
                    .save_shuangpin(previous.revision, custom("new"))
                    .is_err()
            );
            let current = store.shuangpin();
            assert_eq!(current.revision, previous.revision);
            assert!(Arc::ptr_eq(&current.scheme, &previous.scheme));
            assert!(!current.recovered);
        };
        fs::create_dir(&backup).unwrap();
        rejected();
        assert_eq!(fs::read(&file.0).unwrap(), bytes);
        fs::remove_dir(&backup).unwrap();
        fs::remove_file(&file.0).unwrap();
        fs::create_dir(&file.0).unwrap();
        rejected();
        assert_eq!(fs::read(&backup).unwrap(), bytes);
        fs::remove_dir(&file.0).unwrap();
        assert_eq!(
            store.save_shuangpin(1, custom("retry")).unwrap().revision,
            2
        );
    }

    #[test]
    fn concurrent_writers_with_one_revision_publish_one_matching_snapshot() {
        let file = TestFile::new();
        let store = file.open();
        let first = store.save_shuangpin(0, custom("old")).unwrap();
        let barrier = Barrier::new(2);
        let save = |scheme| {
            let revision = store.shuangpin().revision;
            barrier.wait();
            store.save_shuangpin(revision, scheme)
        };
        let a = custom("a");
        let b = custom("b");
        let results = thread::scope(|scope| {
            let worker = scope.spawn(|| save(a));
            let other = save(b);
            (worker.join().unwrap(), other)
        });
        let winner = match results {
            (Ok(winner), Err(e)) | (Err(e), Ok(winner)) if e.kind() == ErrorKind::WouldBlock => {
                winner
            }
            _ => panic!("expected exactly one write and one revision conflict"),
        };
        assert_eq!(winner.revision, first.revision + 1);
        assert!(Arc::ptr_eq(&store.shuangpin().scheme, &winner.scheme));
        let persisted = file.open().shuangpin();
        assert_eq!(persisted.revision, winner.revision);
        assert_eq!(persisted.scheme.source(), winner.scheme.source());
        assert_eq!(
            read(&file.0.with_extension("bak")).unwrap().scheme.source(),
            first.scheme.source()
        );
    }

    #[test]
    fn only_strict_versioned_objects_with_valid_schemes_are_accepted() {
        let file = TestFile::new();
        let source = serde_json::to_string(&custom("ok").source()).unwrap();
        for invalid in [
            format!(r#"[1,{source},1]"#),
            format!(r#"{{"schema_version":2,"source":{source},"revision":1}}"#),
            format!(r#"{{"schema_version":1,"source":{source}}}"#),
            format!(r#"{{"schema_version":1,"source":{source},"revision":"1"}}"#),
            format!(r#"{{"schema_version":1,"source":{source},"revision":-1}}"#),
            format!(r#"{{"schema_version":1,"source":{source},"revision":1,"unknown":0}}"#),
            format!(r#"{{"schema_version":1,"source":{source},"revision":1,"revision":2}}"#),
            r#"{"schema_version":1,"source":"invalid","revision":1}"#.into(),
        ] {
            fs::write(&file.0, invalid).unwrap();
            assert!(read(&file.0).is_err());
        }
    }

    #[test]
    fn byte_limits_are_inclusive_and_max_revision_never_wraps() {
        let file = TestFile::new();
        let mut source = custom("limits").source();
        source.push_str(&"\n".repeat(MAX_SOURCE_BYTES - source.len()));
        let mut document = ShuangpinFile {
            schema_version: 1,
            source,
            revision: u64::MAX,
        };
        let mut bytes = serde_json::to_vec(&document).unwrap();
        bytes.resize(MAX_FILE_BYTES, b' ');
        fs::write(&file.0, &bytes).unwrap();
        let store = file.open();
        let loaded = store.shuangpin();
        assert_eq!(loaded.revision, u64::MAX);
        assert_eq!(loaded.scheme.source(), document.source);
        assert!(
            store
                .save_shuangpin(loaded.revision, custom("next"))
                .is_err()
        );
        assert_eq!(store.shuangpin().revision, u64::MAX);
        assert_eq!(fs::read(&file.0).unwrap(), bytes);
        bytes.push(b' ');
        fs::write(&file.0, bytes).unwrap();
        assert!(read(&file.0).is_err());
        document.source.push('\n');
        fs::write(&file.0, serde_json::to_vec(&document).unwrap()).unwrap();
        assert!(read(&file.0).is_err());
    }
}
