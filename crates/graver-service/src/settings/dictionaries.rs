use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use graver_engine::DictionaryWords;
use graver_ipc::{DictionaryInfo, valid_dictionary_name};
use serde::{Deserialize, Serialize};
use windows::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE},
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FileDispositionInfo, SetFileInformationByHandle,
    },
};

use super::{Store, replace};

const MAX_PACKAGES: usize = 32;
const MAX_BYTES: usize = 256 * 1024;
const MAX_PER_CODE: usize = 128;
const SWITCHES: &str = "enabled-v1.json";

#[derive(Default)]
pub(super) struct Dictionaries(RwLock<Snapshot>);

#[derive(Default)]
struct Snapshot {
    packages: BTreeMap<String, Package>,
    words: Arc<DictionaryWords>,
}

#[derive(Clone)]
struct Package {
    info: DictionaryInfo,
    path: PathBuf,
    source: Arc<str>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Switch {
    name: String,
    enabled: bool,
}

fn rows(source: &str) -> impl Iterator<Item = io::Result<(&str, &str, u32)>> {
    source
        .strip_prefix('\u{feff}')
        .unwrap_or(source)
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let invalid = ErrorKind::InvalidData;
            let (code, value) = line.split_once('\t').ok_or(invalid)?;
            let (word, frequency) = match value.split_once('\t') {
                None => (value, 1),
                Some((word, freq)) if freq.bytes().all(|b| b.is_ascii_digit()) => {
                    (word, freq.parse::<u32>().map_err(|_| invalid)?)
                }
                _ => return Err(invalid.into()),
            };
            if !(1..=64).contains(&code.len())
                || !code.bytes().all(|b| b.is_ascii_lowercase())
                || word.trim().is_empty()
                || word.encode_utf16().count() > 32
                || word.chars().any(char::is_control)
                || frequency == 0
            {
                return Err(invalid.into());
            }
            Ok((code, word, frequency))
        })
}

impl Package {
    fn parse(name: String, path: PathBuf, source: &str, enabled: bool) -> io::Result<Self> {
        if source.len() > MAX_BYTES {
            return Err(ErrorKind::InvalidInput.into());
        }
        let count = rows(source).try_fold(0, |n, row| row.map(|_| n + 1))?;
        if count == 0 {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(Self {
            info: DictionaryInfo {
                name,
                count,
                enabled,
            },
            path,
            source: Arc::from(source),
        })
    }
}

impl Snapshot {
    fn build(packages: BTreeMap<String, Package>) -> Self {
        // Stable sorting retains package-name order, then source line order.
        // Choose the highest-frequency copy before applying the per-code cap.
        let mut grouped = BTreeMap::<&str, Vec<(&str, u32)>>::new();
        for package in packages.values().filter(|p| p.info.enabled) {
            for row in rows(&package.source) {
                let (code, word, freq) = row.expect("immutable, validated dictionary");
                grouped.entry(code).or_default().push((word, freq));
            }
        }
        let words = grouped
            .into_iter()
            .map(|(code, mut candidates)| {
                candidates.sort_by_key(|&(_, freq)| Reverse(freq));
                let mut seen = HashSet::new();
                let words = candidates
                    .into_iter()
                    .filter(|&(word, _)| seen.insert(word))
                    .take(MAX_PER_CODE)
                    .map(|(word, _)| word.to_owned())
                    .collect();
                (code.to_owned(), words)
            })
            .collect();
        Self {
            packages,
            words: Arc::new(words),
        }
    }

    fn save_switches(&self, path: &Path) -> io::Result<()> {
        match fs::symlink_metadata(path) {
            Ok(metadata) => check_type(&metadata, false)?,
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let switches: Vec<_> = self
            .packages
            .values()
            .map(|p| Switch {
                name: p.info.name.clone(),
                enabled: p.info.enabled,
            })
            .collect();
        replace(path, &serde_json::to_vec_pretty(&switches)?)
    }
}

fn check_type(metadata: &fs::Metadata, directory: bool) -> io::Result<()> {
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || (directory && !metadata.is_dir())
        || (!directory && !metadata.is_file())
    {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

// Open each component without following reparse points and deny rename/delete
// while resolving its children. Only Graver and dictionaries may be created.
fn hold_directories(dir: &Path, create: bool) -> io::Result<Vec<File>> {
    if !dir.is_absolute() || dir.components().any(|part| part == Component::ParentDir) {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut options = File::options();
    options
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0);
    let mut handles = Vec::new();
    for (depth, path) in dir
        .ancestors()
        .enumerate()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let file = match options.open(path) {
            Err(e) if create && depth <= 1 && e.kind() == ErrorKind::NotFound => {
                fs::create_dir(path)?;
                options.open(path)?
            }
            result => result?,
        };
        check_type(&file.metadata()?, true)?;
        handles.push(file);
    }
    Ok(handles)
}

fn open_file(path: &Path, delete: bool) -> io::Result<File> {
    let file = File::options()
        .access_mode(GENERIC_READ.0 | if delete { DELETE.0 } else { 0 })
        .share_mode(if delete { 0 } else { FILE_SHARE_READ.0 })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    check_type(&file.metadata()?, false)?;
    Ok(file)
}

fn read(path: &Path, limit: usize) -> io::Result<String> {
    let mut source = String::new();
    open_file(path, false)?
        .take(limit as u64 + 1)
        .read_to_string(&mut source)?;
    if source.len() > limit {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(source)
}

fn switches(path: &Path) -> io::Result<BTreeMap<String, bool>> {
    let source = match read(path, 16 * 1024) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(BTreeMap::new()),
        result => result?,
    };
    let entries: Vec<Switch> = serde_json::from_str(&source)?;
    let mut states = BTreeMap::new();
    for entry in entries {
        if states.len() >= MAX_PACKAGES
            || !valid_dictionary_name(&entry.name)
            || states
                .insert(entry.name.to_uppercase(), entry.enabled)
                .is_some()
        {
            return Err(ErrorKind::InvalidData.into());
        }
    }
    Ok(states)
}

fn package_name(path: &Path) -> Option<&str> {
    if !path.extension()?.eq_ignore_ascii_case("tsv") {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let name = if stem
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case("pkg-"))
    {
        &stem[4..]
    } else {
        // Bare device names are unsafe to open even with a .tsv extension.
        let upper = stem.to_ascii_uppercase();
        if matches!(upper.as_str(), "CON" | "NUL" | "AUX" | "PRN")
            || upper
                .strip_prefix("COM")
                .or_else(|| upper.strip_prefix("LPT"))
                .is_some_and(|suffix| {
                    suffix.chars().count() == 1 && suffix.starts_with(char::is_numeric)
                })
        {
            return None;
        }
        stem
    };
    valid_dictionary_name(name).then_some(name)
}

// A hand-placed X.tsv and an imported pkg-X.tsv have the same logical name.
// Keep an ambiguous name reserved but never choose a target for it implicitly.
fn files(dir: &Path) -> io::Result<BTreeMap<String, Option<PathBuf>>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if let Some(name) = package_name(&path) {
            files
                .entry(name.to_uppercase())
                .and_modify(|path| *path = None)
                .or_insert(Some(path));
        }
    }
    Ok(files)
}

impl Dictionaries {
    pub(super) fn load(settings: &Path) -> Self {
        let dir = settings.with_file_name("dictionaries");
        let Ok(_handles) = hold_directories(&dir, false) else {
            return Self::default();
        };
        let Ok(files) = files(&dir) else {
            return Self::default();
        };
        let states = switches(&dir.join(SWITCHES));
        let mut packages = BTreeMap::new();
        for (key, path) in files {
            let Some(path) = path else { continue };
            let Some(name) = package_name(&path) else {
                continue;
            };
            // New files default on; a damaged list must not revive disabled data.
            let enabled = states
                .as_ref()
                .is_ok_and(|s| s.get(&key).copied().unwrap_or(true));
            if let Ok(source) = read(&path, MAX_BYTES)
                && let Ok(package) = Package::parse(name.to_owned(), path, &source, enabled)
            {
                packages.insert(key, package);
                if packages.len() == MAX_PACKAGES {
                    break;
                }
            }
        }
        Self(RwLock::new(Snapshot::build(packages)))
    }
}

// The handle has DELETE access and is held until the manifest replacement.
// Reversing the pending disposition rolls back without reopening a pathname.
fn delete_on_close(file: &File, delete: bool) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: delete };
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            std::ptr::from_ref(&info).cast(),
            size_of_val(&info) as u32,
        )
    }
    .map_err(io::Error::other)
}

enum Change<'a> {
    Install(&'a str),
    Enable(bool),
    Delete,
}

impl Store {
    pub fn dictionaries(&self) -> Vec<DictionaryInfo> {
        self.dictionaries
            .0
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .packages
            .values()
            .map(|p| p.info.clone())
            .collect()
    }

    pub fn dictionary_words(&self) -> Arc<DictionaryWords> {
        self.dictionaries
            .0
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .words
            .clone()
    }

    pub fn install_dictionary(&self, name: &str, source: &str) -> io::Result<()> {
        self.change_dictionary(name, Change::Install(source))
    }

    pub fn enable_dictionary(&self, name: &str, enabled: bool) -> io::Result<()> {
        self.change_dictionary(name, Change::Enable(enabled))
    }

    pub fn delete_dictionary(&self, name: &str) -> io::Result<()> {
        self.change_dictionary(name, Change::Delete)
    }

    fn change_dictionary(&self, name: &str, change: Change<'_>) -> io::Result<()> {
        if !valid_dictionary_name(name) {
            return Err(ErrorKind::InvalidInput.into());
        }
        let _writer = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let dir = self.writable_path()?.with_file_name("dictionaries");
        let key = name.to_uppercase();
        let mut packages = self
            .dictionaries
            .0
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .packages
            .clone();
        let path = match change {
            Change::Install(source) => {
                if packages.contains_key(&key) {
                    return Err(ErrorKind::AlreadyExists.into());
                }
                if packages.len() >= MAX_PACKAGES {
                    return Err(ErrorKind::InvalidInput.into());
                }
                let path = dir.join(format!("pkg-{name}.tsv"));
                packages.insert(
                    key.clone(),
                    Package::parse(name.to_owned(), path.clone(), source, true)?,
                );
                path
            }
            Change::Enable(enabled) => {
                let package = packages.get_mut(&key).ok_or(ErrorKind::NotFound)?;
                package.info.enabled = enabled;
                package.path.clone()
            }
            Change::Delete => packages.remove(&key).ok_or(ErrorKind::NotFound)?.path,
        };
        let installing = matches!(change, Change::Install(_));
        let _handles = hold_directories(&dir, installing)?;
        let existing = files(&dir)?;
        if installing {
            if existing.contains_key(&key) {
                return Err(ErrorKind::AlreadyExists.into());
            }
            if existing.len() >= MAX_PACKAGES {
                return Err(ErrorKind::InvalidInput.into());
            }
        } else if existing.get(&key).and_then(Option::as_ref) != Some(&path) {
            return Err(ErrorKind::NotFound.into());
        }
        let next = Snapshot::build(packages);
        let manifest = dir.join(SWITCHES);
        match change {
            Change::Install(source) => {
                let mut file = File::options()
                    .write(true)
                    .create_new(true)
                    .access_mode(GENERIC_WRITE.0 | DELETE.0)
                    .share_mode(0)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                    .open(path)?;
                delete_on_close(&file, true)?;
                file.write_all(source.as_bytes())?;
                file.sync_all()?;
                next.save_switches(&manifest)?;
                delete_on_close(&file, false)?;
            }
            Change::Enable(_) => {
                let _file = open_file(&path, false)?;
                next.save_switches(&manifest)?;
            }
            Change::Delete => {
                let file = open_file(&path, true)?;
                delete_on_close(&file, true)?;
                if let Err(e) = next.save_switches(&manifest) {
                    delete_on_close(&file, false)?;
                    return Err(e);
                }
            }
        }
        *self
            .dictionaries
            .0
            .write()
            .unwrap_or_else(|e| e.into_inner()) = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::TestDir;
    use std::sync::Barrier;
    use std::thread;

    fn open(root: &TestDir) -> Store {
        Store::load(root.0.join("settings-v1.json"))
    }

    #[test]
    fn import_switch_and_delete_preserve_order_across_restarts_and_old_snapshots() {
        let root = TestDir::new();
        let dir = root.0.join("dictionaries");
        let store = open(&root);
        assert!(!dir.exists());
        assert!(store.dictionaries().is_empty());
        let original = store.dictionary_words();
        let source = "\u{feff}# first\r\n\r\na\tdefault\r\na\ta\t5\r\na\tb\t5\r\nb\tx";
        store
            .install_dictionary("Beta", "a\tbest\t4294967295\na\tc\t5\na\ta\t2")
            .unwrap();
        let beta = store.dictionary_words();
        store.install_dictionary("Alpha", source).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("pkg-Alpha.tsv")).unwrap(),
            source
        );
        let both = store.dictionary_words();
        assert!(original.is_empty());
        assert_eq!(beta["a"], ["best", "c", "a"]);
        assert_eq!(both["a"], ["best", "a", "b", "c", "default"]);
        assert_eq!(both["b"], ["x"]);
        assert_eq!(
            store.dictionaries(),
            [
                DictionaryInfo {
                    name: "Alpha".into(),
                    count: 4,
                    enabled: true
                },
                DictionaryInfo {
                    name: "Beta".into(),
                    count: 3,
                    enabled: true
                },
            ]
        );
        assert_eq!(open(&root).dictionary_words(), both);
        store.enable_dictionary("ALPHA", false).unwrap();
        assert_eq!(store.dictionary_words(), beta);
        let reopened = open(&root);
        assert!(!reopened.dictionaries()[0].enabled);
        assert_eq!(reopened.dictionary_words(), beta);
        reopened.enable_dictionary("alpha", true).unwrap();
        assert_eq!(reopened.dictionary_words(), both);
        reopened.delete_dictionary("aLPHA").unwrap();
        assert_eq!(reopened.dictionary_words(), beta);
        assert!(!dir.join("pkg-Alpha.tsv").exists());
        assert_eq!(open(&root).dictionary_words(), beta);
        assert_eq!(
            reopened.delete_dictionary("Alpha").unwrap_err().kind(),
            ErrorKind::NotFound
        );
        assert_eq!(
            reopened
                .enable_dictionary("Alpha", true)
                .unwrap_err()
                .kind(),
            ErrorKind::NotFound
        );
    }

    #[test]
    fn rejected_rows_or_names_do_not_install_partial_packages() {
        let root = TestDir::new();
        let store = open(&root);
        for name in [
            "",
            "..",
            "../file",
            "a\\b",
            "a.tsv",
            " a",
            "x:y",
            "x\0y",
            &"x".repeat(49),
        ] {
            for result in [
                store.install_dictionary(name, "s\tw"),
                store.enable_dictionary(name, true),
                store.delete_dictionary(name),
            ] {
                assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidInput);
            }
        }
        assert!(
            store
                .install_dictionary("test", "\u{feff}\r\n# empty\n")
                .is_err()
        );
        for bad in [
            "no tab",
            "\tx",
            "x\t",
            "A\tw",
            "a'b\tw",
            "a0\tw",
            "a\t ",
            "a\tw\0x",
            "s\tw\t",
            "s\tw\t0",
            "s\tw\t-1",
            "s\tw\t+1",
            "s\tw\t1.2",
            "s\tw\t4294967296",
            "s\tw\t1\t2",
            "\u{feff}s\tw",
            &format!("{}\tw", "a".repeat(65)),
            &format!("s\t{}", "\u{20000}".repeat(17)),
        ] {
            let source = format!("a\tvalid\n{bad}\nb\tignored");
            assert_eq!(
                store
                    .install_dictionary("test", &source)
                    .unwrap_err()
                    .kind(),
                ErrorKind::InvalidData,
                "{bad:?}"
            );
        }
        let code = "a".repeat(64);
        let word = "\u{20000}".repeat(16);
        let mut source = format!("{code}\t{word}\n#");
        source.push_str(&"x".repeat(MAX_BYTES - source.len()));
        assert_eq!(
            store
                .install_dictionary("test", &format!("{source}x"))
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput
        );
        assert!(!root.0.join("dictionaries").exists());
        store.install_dictionary("CON", &source).unwrap();
        assert_eq!(open(&root).dictionary_words()[&code], [word]);
        assert!(root.0.join("dictionaries/pkg-CON.tsv").is_file());
    }

    #[test]
    fn manually_placed_files_are_validated_and_ambiguous_names_are_reserved() {
        let root = TestDir::new();
        let dir = root.0.join("dictionaries");
        fs::create_dir(&dir).unwrap();
        for name in ["Foo.tsv", "pkg-FOO.tsv", "x.bad.tsv", "a.txt"] {
            fs::write(dir.join(name), "a\thidden").unwrap();
        }
        fs::write(dir.join("broken.tsv"), "a\tok\na\tbroken\t0").unwrap();
        fs::write(dir.join("encoding.tsv"), [0xff, 0xfe]).unwrap();
        fs::write(
            dir.join("too-big.tsv"),
            format!("a\tword\n#{}", "x".repeat(MAX_BYTES)),
        )
        .unwrap();
        fs::write(dir.join("\u{00c4}pfel.TSV"), "a\tfruit").unwrap();
        let store = open(&root);
        assert_eq!(store.dictionaries().len(), 1);
        assert_eq!(store.dictionary_words()["a"], ["fruit"]);
        for name in ["foo", "\u{00e4}pfel", "broken"] {
            assert_eq!(
                store.install_dictionary(name, "a\tnew").unwrap_err().kind(),
                ErrorKind::AlreadyExists
            );
        }
        assert_eq!(
            store.delete_dictionary("foo").unwrap_err().kind(),
            ErrorKind::NotFound
        );
        store.enable_dictionary("\u{00e4}pfel", false).unwrap();
        fs::write(dir.join("new.tsv"), "a\tnew").unwrap();
        let reopened = open(&root);
        assert_eq!(reopened.dictionary_words()["a"], ["new"]);
        reopened.delete_dictionary("\u{00c4}pfel").unwrap();
        assert!(!dir.join("\u{00c4}pfel.TSV").exists());
        assert_eq!(
            fs::read_to_string(dir.join("Foo.tsv")).unwrap(),
            "a\thidden"
        );
    }

    #[test]
    fn reparse_points_cannot_redirect_the_directory_package_or_manifest() {
        use std::os::windows::fs::{symlink_dir, symlink_file};
        use windows::Win32::Foundation::ERROR_PRIVILEGE_NOT_HELD;

        let root = TestDir::new();
        let dir = root.0.join("dictionaries");
        let outside = root.0.join("outside");
        fs::create_dir(&outside).unwrap();
        let target = outside.join("untouched.tsv");
        fs::write(&target, "x\toutside").unwrap();
        // Developer Mode or SeCreateSymbolicLinkPrivilege is required on Windows.
        if let Err(e) = symlink_dir(&outside, &dir) {
            if e.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD.0 as i32) {
                eprintln!("symbolic links unavailable: {e}");
                return;
            }
            panic!("{e}");
        }
        let store = open(&root);
        assert!(store.dictionaries().is_empty());
        assert!(store.install_dictionary("test", "x\tinside").is_err());
        assert!(!outside.join("pkg-test.tsv").exists());
        fs::remove_dir(&dir).unwrap();
        store.install_dictionary("test", "x\tinside").unwrap();
        let installed = dir.join("pkg-test.tsv");
        fs::remove_file(&installed).unwrap();
        symlink_file(&target, &installed).unwrap();
        assert!(open(&root).dictionary_words().is_empty());
        assert!(store.enable_dictionary("test", false).is_err());
        assert!(store.delete_dictionary("test").is_err());
        assert!(installed.is_symlink());
        fs::remove_file(&installed).unwrap();
        fs::write(&installed, "x\tinside").unwrap();
        let manifest = dir.join(SWITCHES);
        fs::remove_file(&manifest).unwrap();
        symlink_file(&target, &manifest).unwrap();
        assert!(!open(&root).dictionaries()[0].enabled);
        assert!(store.delete_dictionary("test").is_err());
        assert!(manifest.is_symlink());
        assert_eq!(store.dictionary_words()["x"], ["inside"]);
        assert_eq!(fs::read_to_string(&installed).unwrap(), "x\tinside");
        assert_eq!(fs::read_to_string(&target).unwrap(), "x\toutside");
    }

    #[test]
    fn failed_switch_replacement_rolls_back_import_delete_and_activation() {
        let root = TestDir::new();
        let dir = root.0.join("dictionaries");
        let store = open(&root);
        store.install_dictionary("first", "a\tkeep").unwrap();
        store.enable_dictionary("first", false).unwrap();
        let before = store.dictionaries();
        // Deny replacement of the real manifest while keeping it readable.
        let blocked = open_file(&dir.join(SWITCHES), false).unwrap();
        assert!(store.enable_dictionary("first", true).is_err());
        assert!(store.install_dictionary("second", "a\tnew").is_err());
        assert!(store.delete_dictionary("first").is_err());
        assert_eq!(store.dictionaries(), before);
        assert!(store.dictionary_words().is_empty());
        assert!(!dir.join("pkg-second.tsv").exists());
        assert_eq!(
            fs::read_to_string(dir.join("pkg-first.tsv")).unwrap(),
            "a\tkeep"
        );
        drop(blocked);
        assert_eq!(open(&root).dictionaries(), before);
        store.enable_dictionary("first", true).unwrap();
        fs::write(dir.join(SWITCHES), "not JSON").unwrap();
        let reopened = open(&root);
        assert!(!reopened.dictionaries()[0].enabled);
        assert!(reopened.dictionary_words().is_empty());
    }

    #[test]
    fn package_and_candidate_limits_apply_after_merging_and_deduplication() {
        let root = TestDir::new();
        let dir = root.0.join("dictionaries");
        fs::create_dir(&dir).unwrap();
        for n in 0..31 {
            fs::write(dir.join(format!("extra{n}.tsv")), "s\tx\t2\ns\tx\t3").unwrap();
        }
        let store = open(&root);
        let mut source = String::new();
        for i in 1..=140 {
            source.push_str(&format!("s\tw{i}\t{i}\n"));
        }
        source.push_str("s\tx\t135\n");
        store.install_dictionary("last", &source).unwrap();
        assert_eq!(store.dictionaries().len(), 32);
        assert_eq!(
            store
                .install_dictionary("overflow", "s\tt")
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput
        );
        let candidates = store.dictionary_words();
        assert_eq!(candidates["s"].len(), 128);
        assert_eq!(candidates["s"][0], "w140");
        assert_eq!(candidates["s"][5], "w135");
        assert_eq!(candidates["s"][6], "x");
        assert_eq!(candidates["s"][127], "w14");
        assert_eq!(open(&root).dictionary_words(), candidates);
    }

    #[test]
    fn duplicate_imports_are_serialized_without_key_readers_waiting_on_the_writer() {
        let root = TestDir::new();
        let store = open(&root);
        let (tx, rx) = std::sync::mpsc::channel();
        thread::scope(|scope| {
            let lock = store.writer.lock().unwrap();
            scope.spawn(|| tx.send(store.dictionary_words()).unwrap());
            let result = rx.recv_timeout(std::time::Duration::from_secs(5));
            drop(lock);
            assert!(result.unwrap().is_empty());
        });
        let barrier = Barrier::new(2);
        let install = |name, source| {
            barrier.wait();
            store.install_dictionary(name, source)
        };
        let (a, b) = thread::scope(|scope| {
            let peer = scope.spawn(|| install("Foo", "a\tfirst"));
            let own = install("FOO", "a\tsecond");
            (peer.join().unwrap(), own)
        });
        let winner = match (a, b) {
            (Ok(()), Err(e)) if e.kind() == ErrorKind::AlreadyExists => "first",
            (Err(e), Ok(())) if e.kind() == ErrorKind::AlreadyExists => "second",
            _ => panic!("only one import can reserve the name"),
        };
        assert_eq!(store.dictionary_words()["a"], [winner]);
        assert_eq!(open(&root).dictionary_words(), store.dictionary_words());
    }
}
