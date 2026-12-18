//! Hunspell, through the C interface of its `hunspell.h`, with the dictionaries found in folders:
//! a `.dic` of words beside an `.aff` of how they inflect, named for their language. Its strings
//! are in the encoding the dictionary says, and end at a NUL, so a word holding one is refused.

use super::{Opened, Setup, c_path, composed, guesses, loaded_from, spellings};
use crate::{Checker, Engine, Found, MOST_GUESSES, Refusal};
use aspen_client_core::spelling::{MOST_DICTIONARIES, Passage, dictionaries, writes_in};
use encoding_rs::Encoding;
use libloading::Library;
use std::collections::{BTreeMap, HashSet};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

/// Hunspell's opaque `Hunhandle`.
type Handle = c_void;

/// The most of the reader's own words read: far more than anyone teaches a spell checker, and
/// little enough to hold.
const MOST_LEARNED_BYTES: u64 = 1 << 20;

/// The most files looked through in one folder for dictionaries. The fullest collections hold
/// under a thousand.
const MOST_FILES: usize = 10_000;

/// The functions used, as `hunspell.h` declares them.
#[derive(Clone, Copy)]
pub struct Api {
    create: unsafe extern "C" fn(*const c_char, *const c_char) -> *mut Handle,
    destroy: unsafe extern "C" fn(*mut Handle),
    spell: unsafe extern "C" fn(*mut Handle, *const c_char) -> c_int,
    add: unsafe extern "C" fn(*mut Handle, *const c_char) -> c_int,
    encoding: unsafe extern "C" fn(*mut Handle) -> *const c_char,
    suggest: unsafe extern "C" fn(*mut Handle, *mut *mut *mut c_char, *const c_char) -> c_int,
    free_list: unsafe extern "C" fn(*mut Handle, *mut *mut *mut c_char, c_int),
}

impl Api {
    /// `None` where the library lacks any of them, being something else.
    pub fn of(library: &'static Library) -> Option<Api> {
        // SAFETY: the types are those `hunspell.h` declares for these names, the same in every
        // release whose soname is looked for.
        unsafe {
            Some(Api {
                create: *library.get(b"Hunspell_create\0").ok()?,
                destroy: *library.get(b"Hunspell_destroy\0").ok()?,
                spell: *library.get(b"Hunspell_spell\0").ok()?,
                add: *library.get(b"Hunspell_add\0").ok()?,
                encoding: *library.get(b"Hunspell_get_dic_encoding\0").ok()?,
                suggest: *library.get(b"Hunspell_suggest\0").ok()?,
                free_list: *library.get(b"Hunspell_free_list\0").ok()?,
            })
        }
    }
}

/// One dictionary, loaded.
struct Dictionary {
    api: Api,
    name: String,
    handle: *mut Handle,
    encoding: &'static Encoding,
}

impl Dictionary {
    /// `None` for one Hunspell does not read, or whose encoding nothing here writes.
    fn load(api: Api, name: &str, dic: &Path) -> Option<Dictionary> {
        let aff = dic.with_extension("aff");
        // Hunspell makes a handle that accepts nothing for files it cannot open, so they are
        // opened first.
        for file in [&aff, &dic.to_owned()] {
            if let Err(error) = std::fs::File::open(file) {
                log::warn!("the dictionary {} was not read: {error}", file.display());
                return None;
            }
        }
        let (aff, dic_path) = (c_path(&aff)?, c_path(dic)?);
        // SAFETY: both are paths ending in a NUL, read before this returns.
        let handle = unsafe { (api.create)(aff.as_ptr(), dic_path.as_ptr()) };
        if handle.is_null() {
            log::warn!("Hunspell did not load the dictionary {}", dic.display());
            return None;
        }
        // SAFETY: the handle is live, and the name it gives is its own string.
        let label = unsafe {
            let label = (api.encoding)(handle);
            if label.is_null() {
                String::new()
            } else {
                CStr::from_ptr(label).to_string_lossy().into_owned()
            }
        };
        let mut dictionary = Dictionary {
            api,
            name: name.to_owned(),
            handle,
            encoding: encoding_rs::UTF_8,
        };
        let Some(encoding) = encoding_named(&label) else {
            log::warn!(
                "the dictionary {} is in an encoding this app does not write ({label})",
                dic.display()
            );
            return None;
        };
        dictionary.encoding = encoding;
        Some(dictionary)
    }

    /// The word in the dictionary's encoding; `None` where that cannot write it.
    fn encoded(&self, word: &str) -> Option<CString> {
        let (bytes, _, replaced) = self.encoding.encode(word);
        if replaced {
            return None;
        }
        CString::new(bytes.into_owned()).ok()
    }

    fn holds(&self, word: &str) -> bool {
        spellings(word).any(|spelling| {
            self.encoded(&spelling).is_some_and(|word| {
                // SAFETY: the handle is live and the word ends in a NUL.
                unsafe { (self.api.spell)(self.handle, word.as_ptr()) != 0 }
            })
        })
    }

    /// Holds `word` right for as long as the dictionary is loaded, in any capitals it may take.
    fn add(&self, word: &str) {
        if writes_in(&self.name, word)
            && let Some(word) = self.encoded(word)
        {
            // SAFETY: the handle is live and the word ends in a NUL.
            unsafe { (self.api.add)(self.handle, word.as_ptr()) };
        }
    }

    fn guesses(&self, word: &str) -> Vec<String> {
        let Some(word) = self.encoded(word) else {
            return Vec::new();
        };
        let mut list: *mut *mut c_char = std::ptr::null_mut();
        // SAFETY: the handle is live and the word ends in a NUL; the list holds as many strings
        // as the call says and is freed by the function that goes with it.
        unsafe {
            let count = (self.api.suggest)(self.handle, &raw mut list, word.as_ptr());
            if list.is_null() {
                return Vec::new();
            }
            let guesses = (0..usize::try_from(count).unwrap_or(0).min(MOST_GUESSES))
                .map(|place| *list.add(place))
                .take_while(|guess| !guess.is_null())
                .filter_map(|guess| {
                    let (guess, broken) = self
                        .encoding
                        .decode_without_bom_handling(CStr::from_ptr(guess).to_bytes());
                    (!broken).then(|| guess.into_owned())
                })
                .collect();
            (self.api.free_list)(self.handle, &raw mut list, count);
            guesses
        }
    }
}

impl Drop for Dictionary {
    fn drop(&mut self) {
        // SAFETY: the handle is this one's alone and is used no more.
        unsafe { (self.api.destroy)(self.handle) };
    }
}

/// The encoding a dictionary's `SET` line names, in the spellings dictionaries use
/// (`ISO8859-1`, `microsoft-cp1251`); one that names none is in Latin-1, as Hunspell holds it.
fn encoding_named(label: &str) -> Option<&'static Encoding> {
    let label = label.trim().to_ascii_lowercase();
    if label.is_empty() {
        return Some(encoding_rs::WINDOWS_1252);
    }
    Encoding::for_label(label.as_bytes())
        .or_else(|| {
            let part = label.strip_prefix("iso8859-")?;
            Encoding::for_label(format!("iso-8859-{part}").as_bytes())
        })
        .or_else(|| {
            let page = label.strip_prefix("microsoft-cp")?;
            Encoding::for_label(format!("windows-{page}").as_bytes())
        })
        // UTF-16 is never written, only read, and no dictionary of Hunspell's is in it.
        .filter(|encoding| encoding.output_encoding() == *encoding)
}

struct Hunspell {
    /// In the reader's order.
    dictionaries: Vec<Dictionary>,
    /// The reader's own words, which each dictionary they could be of was given, and the file
    /// they are kept in.
    learned: HashSet<String>,
    learned_file: PathBuf,
}

/// Hunspell with the system's dictionaries for a reader of `languages`.
pub fn of_the_system(api: Api, setup: &Setup, languages: &[String]) -> Opened {
    let there = installed(&setup.folders);
    open(api, setup, &wanted(&there, languages), None)
}

/// Hunspell with the dictionaries of a `folder` the reader chose: every one in it, where they are
/// few enough to have been put there by hand, else those of `languages`.
pub fn of_a_folder(
    api: Api,
    setup: &Setup,
    folder: &Path,
    languages: &[String],
) -> Result<Opened, Refusal> {
    let there = installed(&[folder.to_owned()]);
    if there.is_empty() {
        return Err(Refusal::NoDictionaries);
    }
    let chosen = if there.len() <= MOST_DICTIONARIES {
        // The reader's languages first, whose guesses come first.
        let mut chosen = wanted(&there, languages);
        for (name, dic) in &there {
            if !chosen.iter().any(|(_, taken)| taken == dic) {
                chosen.push((name.clone(), dic.clone()));
            }
        }
        chosen
    } else {
        wanted(&there, languages)
    };
    if chosen.is_empty() {
        return Err(Refusal::NoneOfLanguages);
    }
    let opened = open(api, setup, &chosen, Some(folder.to_owned()));
    if opened.found.dictionaries.is_empty() {
        return Err(Refusal::NoDictionaries);
    }
    Ok(opened)
}

fn wanted(there: &BTreeMap<String, PathBuf>, languages: &[String]) -> Vec<(String, PathBuf)> {
    let names: Vec<String> = there.keys().cloned().collect();
    dictionaries(languages, &names)
        .into_iter()
        .filter_map(|name| Some((name.clone(), there.get(&name)?.clone())))
        .collect()
}

fn open(api: Api, setup: &Setup, chosen: &[(String, PathBuf)], folder: Option<PathBuf>) -> Opened {
    let mut loaded: Vec<PathBuf> = Vec::new();
    let mut dictionaries = Vec::new();
    for (name, dic) in chosen {
        // Distributions give one dictionary several names by links (`en_AG` to `en_GB`).
        let file = std::fs::canonicalize(dic).unwrap_or_else(|_| dic.clone());
        if loaded.contains(&file) {
            continue;
        }
        if let Some(dictionary) = Dictionary::load(api, name, dic) {
            loaded.push(file);
            dictionaries.push(dictionary);
        }
    }
    let learned = learned(&setup.learned);
    for dictionary in &dictionaries {
        learned.iter().for_each(|word| dictionary.add(word));
    }
    let found = Found {
        checker: Checker::Hunspell,
        library: loaded_from(api.create as *const c_void),
        dictionaries: dictionaries
            .iter()
            .map(|dictionary| dictionary.name.clone())
            .collect(),
        folder,
    };
    Opened {
        engine: Box::new(Hunspell {
            dictionaries,
            learned,
            learned_file: setup.learned.clone(),
        }),
        found,
    }
}

/// The dictionaries in `folders`, by name, with their `.dic`; one in an earlier folder wins.
fn installed(folders: &[PathBuf]) -> BTreeMap<String, PathBuf> {
    let mut there = BTreeMap::new();
    for folder in folders {
        let Ok(files) = std::fs::read_dir(folder) else {
            continue;
        };
        for file in files.take(MOST_FILES).filter_map(Result::ok) {
            let path = file.path();
            if path.extension().is_none_or(|extension| extension != "dic")
                || !path.is_file()
                || !path.with_extension("aff").is_file()
            {
                continue;
            }
            // Hyphenation patterns go by `.dic` too, and stand beside the dictionaries.
            if let Some(name) = path.file_stem().and_then(|name| name.to_str())
                && !name.starts_with("hyph_")
            {
                there.entry(name.to_owned()).or_insert(path);
            }
        }
    }
    there
}

/// The words the reader taught, from their file.
fn learned(file: &Path) -> HashSet<String> {
    let mut read = Vec::new();
    match std::fs::File::open(file) {
        Ok(file) => {
            if let Err(error) = file.take(MOST_LEARNED_BYTES).read_to_end(&mut read) {
                log::warn!("the learned words were not read: {error}");
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => log::warn!("the learned words were not read: {error}"),
    }
    String::from_utf8_lossy(&read)
        .lines()
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Engine for Hunspell {
    fn reads_the_line(&self) -> bool {
        false
    }

    fn wrong(&mut self, passage: &Passage) -> Vec<bool> {
        passage
            .written()
            .map(|word| {
                let word = composed(word);
                let mut asked = self
                    .dictionaries
                    .iter()
                    .filter(|dictionary| writes_in(&dictionary.name, &word))
                    .peekable();
                asked.peek().is_some() && !asked.any(|dictionary| dictionary.holds(&word))
            })
            .collect()
    }

    fn guesses(&mut self, passage: &Passage) -> Vec<String> {
        let Some(word) = passage.written().next().map(composed) else {
            return Vec::new();
        };
        let dictionaries = self
            .dictionaries
            .iter()
            .filter(|dictionary| writes_in(&dictionary.name, &word));
        guesses(&word, dictionaries, Dictionary::guesses)
    }

    /// Keeps the word in the app's own file too: a dictionary holds a word it is given only while
    /// it is loaded.
    fn learn(&mut self, word: &str) {
        let word = composed(word);
        if word.contains(['\n', '\r']) || !self.learned.insert(word.clone()) {
            return;
        }
        for dictionary in &self.dictionaries {
            dictionary.add(&word);
        }
        let kept = self
            .learned_file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.learned_file)
            })
            .and_then(|mut file| file.write_all(format!("{word}\n").as_bytes()));
        if let Err(error) = kept {
            log::warn!("a learned word was not kept: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dictionarys_encoding_is_read_in_the_spellings_dictionaries_use() {
        for (label, expected) in [
            ("UTF-8", encoding_rs::UTF_8),
            ("ISO8859-1", encoding_rs::WINDOWS_1252),
            ("ISO8859-2", encoding_rs::ISO_8859_2),
            ("ISO8859-15", encoding_rs::ISO_8859_15),
            ("KOI8-R", encoding_rs::KOI8_R),
            ("microsoft-cp1251", encoding_rs::WINDOWS_1251),
            ("", encoding_rs::WINDOWS_1252),
        ] {
            assert_eq!(encoding_named(label), Some(expected), "{label}");
        }
        assert_eq!(encoding_named("ISCII-DEVANAGARI"), None);
        assert_eq!(encoding_named("UTF-16LE"), None);
    }
}
