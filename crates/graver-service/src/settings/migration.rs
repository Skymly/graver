use super::{Phrases, Pinned, Shuangpin, Store, replace};
use graver_engine::{PhraseBook, ShuangpinScheme};
use graver_ipc::{PinnedEntry, Settings, valid_pins};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path, sync::Arc};

const MAX_BYTES: usize = 512 * 1024;
pub(super) const JOURNAL: &str = "import-v1.pending";
const FILES: [&str; 4] = [
    "settings-v1.json",
    "phrases-v1.txt",
    "pinned-v1.json",
    "shuangpin-v1.json",
];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    schema_version: u32,
    settings: Settings,
    phrases: String,
    pinned: Vec<PinnedEntry>,
    custom_shuangpin: String,
}

impl Package {
    fn source(&self) -> Result<String, &'static str> {
        let text = serde_json::to_string(self).map_err(|_| "config:invalid")?;
        if text.len() > MAX_BYTES {
            return Err("config:too_large");
        }
        Ok(text)
    }

    fn parse(text: &str) -> Result<Self, &'static str> {
        if text.len() > MAX_BYTES {
            return Err("config:too_large");
        }
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut package: Self = serde_json::from_str(text).map_err(|_| "config:invalid")?;
        // The IPC defaults support existing installations. A migration, by
        // contrast, is a complete replacement, never a partial settings patch.
        let original: serde_json::Value =
            serde_json::from_str(text).map_err(|_| "config:invalid")?;
        if package.schema_version != 1
            || package.settings.validate().is_err()
            || !valid_pins(&package.pinned)
            || original != serde_json::to_value(&package).map_err(|_| "config:invalid")?
        {
            return Err("config:invalid");
        }
        package.settings.learn = false;
        Ok(package)
    }
}

/// Only paths fixed by this build can be restored. A crash anywhere before
/// removal of the marker rolls all four files back before settings are read.
pub(super) fn recover(settings: &Path) -> io::Result<bool> {
    let marker = settings.with_file_name(JOURNAL);
    if !marker.try_exists()? {
        return Ok(false);
    }
    let mut originals = Vec::new();
    for name in FILES {
        let path = settings.with_file_name(name);
        let backup = path.with_extension("bak");
        if fs::metadata(&backup)?.len() > MAX_BYTES as u64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let data = if name == FILES[0] {
            let mut settings = super::read(&backup)?;
            settings.learn = false;
            serde_json::to_vec_pretty(&settings)?
        } else {
            fs::read(backup)?
        };
        originals.push((path, data));
    }
    for (path, data) in originals {
        replace(&path, &data)?;
    }
    fs::remove_file(marker)?;
    Ok(true)
}

impl Store {
    pub fn export_config(&self) -> Result<String, &'static str> {
        let _guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        Package {
            schema_version: 1,
            settings: self.snapshot().0,
            phrases: self.phrases().book.source(),
            pinned: Arc::unwrap_or_clone(self.pinned().entries),
            custom_shuangpin: self.shuangpin().scheme.source(),
        }
        .source()
    }

    pub fn import_config(&self, source: &str) -> Result<String, &'static str> {
        let mut package = Package::parse(source)?;
        let book = PhraseBook::parse(&package.phrases).map_err(|_| "config:invalid")?;
        let scheme =
            ShuangpinScheme::parse(&package.custom_shuangpin).map_err(|_| "config:invalid")?;
        package.phrases = book.source();
        package.custom_shuangpin = scheme.source();
        let result = package.source()?;
        let _guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let old_pins = self.pinned();
        let old_layout = self.shuangpin();
        let old_phrases = self.phrases();
        let new_pins = Pinned::new(
            old_pins.revision.checked_add(1).ok_or("config:write")?,
            package.pinned,
        );
        let new_layout = Shuangpin {
            scheme: Arc::new(scheme),
            revision: old_layout.revision.checked_add(1).ok_or("config:write")?,
            recovered: false,
        };
        let new_phrases = Phrases {
            book: Arc::new(book),
            revision: old_phrases.revision.checked_add(1).ok_or("config:write")?,
            recovered: false,
        };
        let write = || -> io::Result<()> {
            let path = self.writable_path()?;
            let marker = path.with_file_name(JOURNAL);
            let previous = [
                serde_json::to_vec_pretty(&self.snapshot().0)?,
                old_phrases.book.source().into_bytes(),
                old_pins.encode()?,
                old_layout.encode()?,
            ];
            let next = [
                serde_json::to_vec_pretty(&package.settings)?,
                package.phrases.into_bytes(),
                new_pins.encode()?,
                new_layout.encode()?,
            ];
            fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
            for (name, data) in FILES.into_iter().zip(previous) {
                replace(&path.with_file_name(name).with_extension("bak"), &data)?;
            }
            replace(&marker, b"1")?;
            let mut written = 0;
            let persist = || -> io::Result<()> {
                for (name, data) in FILES.into_iter().zip(next) {
                    replace(&path.with_file_name(name), &data)?;
                    written += 1;
                }
                fs::remove_file(&marker)
            };
            if let Err(error) = persist() {
                for name in &FILES[..written] {
                    let file = path.with_file_name(name);
                    replace(&file, &fs::read(file.with_extension("bak"))?)?;
                }
                fs::remove_file(marker)?;
                return Err(error);
            }
            Ok(())
        };
        write().map_err(|_| "config:write")?;
        // Acquire in the same order as the input snapshot. No disk I/O occurs
        // under these locks; in-flight compositions keep their previous Arcs.
        let mut settings = self.current.write().unwrap_or_else(|e| e.into_inner());
        let mut phrases = self.phrases.write().unwrap_or_else(|e| e.into_inner());
        let mut pinned = self.pinned.write().unwrap_or_else(|e| e.into_inner());
        let mut shuangpin = self.shuangpin.write().unwrap_or_else(|e| e.into_inner());
        *settings = (package.settings, false);
        *phrases = new_phrases;
        *pinned = new_pins;
        *shuangpin = Some(new_layout);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::TestDir;
    use serde_json::json;

    #[test]
    fn strict_schema_does_not_silently_reset_a_partial_package_or_touch_disk() {
        let dir = TestDir::new();
        let store = Store::load(dir.0.join(FILES[0]));
        let source = store.export_config().unwrap();
        let original: serde_json::Value = serde_json::from_str(&source).unwrap();
        for (field, bad) in [
            ("schema_version", json!(2)),
            ("extra", json!(true)),
            ("phrases", json!("bad")),
            ("custom_shuangpin", json!("incomplete")),
            ("pinned", json!([["shi", "时"]])),
            (
                "pinned",
                json!([{"code":"foo","word":"a"},{"code":"foo","word":"a"}]),
            ),
        ] {
            let mut value = original.clone();
            value[field] = bad;
            assert_eq!(
                store.import_config(&value.to_string()),
                Err("config:invalid")
            );
        }
        let mut value = original;
        value["settings"].as_object_mut().unwrap().remove("learn");
        assert_eq!(
            store.import_config(&value.to_string()),
            Err("config:invalid")
        );
        assert_eq!(
            store.import_config(&source.replacen('{', "{\"schema_version\":1,", 1)),
            Err("config:invalid")
        );
        assert_eq!(
            store.import_config(&"x".repeat(MAX_BYTES + 1)),
            Err("config:too_large")
        );
        assert_eq!(store.export_config().unwrap(), source);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }

    #[test]
    fn import_disables_learning_before_publish_and_rejects_stale_editors() {
        let from = TestDir::new();
        let a = Store::load(from.0.join(FILES[0]));
        a.save(Settings {
            learn: true,
            traditional: true,
            ..Default::default()
        })
        .unwrap();
        a.save_phrases(
            a.phrases().revision,
            PhraseBook::parse("ce=1,测试").unwrap(),
        )
        .unwrap();
        a.save_pinned(
            0,
            vec![PinnedEntry {
                code: "shi".into(),
                word: "时".into(),
            }],
        )
        .unwrap();
        a.save_shuangpin(0, ShuangpinScheme::preset("abc").unwrap())
            .unwrap();
        let package = a.export_config().unwrap();
        let to = TestDir::new();
        let path = to.0.join(FILES[0]);
        let b = Store::load(path.clone());
        let old = b.phrases().revision;
        let result = b.import_config(&package).unwrap();
        assert!(!b.snapshot().0.learn && b.snapshot().0.traditional);
        assert_eq!(b.export_config().unwrap(), result);
        assert!(b.save_phrases(old, PhraseBook::default()).is_err());
        assert!(b.save_pinned(0, vec![]).is_err());
        assert!(b.save_shuangpin(0, a.shuangpin().scheme).is_err());
        for name in FILES {
            assert!(to.0.join(name).with_extension("bak").is_file());
        }
        assert_eq!(Store::load(path).export_config().unwrap(), result);
    }

    #[test]
    fn each_input_snapshot_observes_a_single_package_during_concurrent_import() {
        let dir = TestDir::new();
        let store = Store::load(dir.0.join(FILES[0]));
        let original = store.export_config().unwrap();
        let mut next: serde_json::Value = serde_json::from_str(&original).unwrap();
        next["settings"]["traditional"] = true.into();
        next["settings"]["learn"] = true.into();
        next["settings"]["input_mode"] = "shuangpin".into();
        next["settings"]["shuangpin_scheme"] = "custom".into();
        next["phrases"] = "custom=1,换包".into();
        next["pinned"] = json!([{"code":"shi","word":"时"}]);
        let next = next.to_string();
        let check = || {
            let snapshot = store.composition();
            let changed = snapshot.settings.traditional;
            assert!(!snapshot.settings.learn);
            assert_eq!(!snapshot.phrases.source().is_empty(), changed);
            assert_eq!(snapshot.pins.contains_key("shi"), changed);
            assert_eq!(snapshot.layout.is_some(), changed);
        };
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                for _ in 0..3 {
                    store.import_config(&next).unwrap();
                    check();
                    store.import_config(&original).unwrap();
                }
            });
            for _ in 0..512 {
                check();
                std::thread::yield_now();
            }
            writer.join().unwrap();
        });
        check();
    }

    #[test]
    fn an_interrupted_write_cannot_reenable_learning_or_overwrite_the_rollback_set() {
        let dir = TestDir::new();
        let path = dir.0.join(FILES[0]);
        let store = Store::load(path.clone());
        store
            .save(Settings {
                learn: true,
                ..Settings::default()
            })
            .unwrap();
        store
            .import_config(&store.export_config().unwrap())
            .unwrap();
        fs::write(dir.0.join(JOURNAL), b"1").unwrap();
        assert!(store.save(Settings::default()).is_err());
        assert!(store.save_pinned(store.pinned().revision, vec![]).is_err());
        assert!(
            store
                .save_phrases(store.phrases().revision, PhraseBook::default())
                .is_err()
        );
        let restored = Store::load(path.clone());
        let (settings, recovered) = restored.snapshot();
        assert!(recovered && !settings.learn);
        assert!(!Store::load(path).snapshot().0.learn);
    }

    #[test]
    fn failed_third_replacement_and_interrupted_import_restore_all_four_files() {
        let dir = TestDir::new();
        let path = dir.0.join(FILES[0]);
        let b = Store::load(path.clone());
        b.save(Settings {
            traditional: true,
            ..Default::default()
        })
        .unwrap();
        b.save_phrases(
            b.phrases().revision,
            PhraseBook::parse("old=1,还原").unwrap(),
        )
        .unwrap();
        let previous = b.export_config().unwrap();
        let incoming = Store::default().export_config().unwrap();
        let blocker = dir.0.join(FILES[2]);
        fs::create_dir(&blocker).unwrap();
        assert_eq!(b.import_config(&incoming), Err("config:write"));
        fs::remove_dir(&blocker).unwrap();
        assert_eq!(b.export_config().unwrap(), previous);
        assert_eq!(Store::load(path.clone()).export_config().unwrap(), previous);
        b.import_config(&incoming).unwrap();
        fs::write(dir.0.join(JOURNAL), b"1").unwrap();
        assert_eq!(Store::load(path).export_config().unwrap(), previous);
        assert!(!dir.0.join(JOURNAL).exists());
    }
}
