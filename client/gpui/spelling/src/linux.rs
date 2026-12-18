//! Linux's spell checkers, opened at run time: Enchant 2, which desktops set up with the reader's
//! own choice of dictionaries and their personal word list, then Hunspell with the dictionaries
//! the system has. A library is opened by its soname, which the dynamic linker finds where the
//! distribution put it, or by the path of a file the reader picked; nothing else is ever opened.
//!
//! Once opened a library stays open for the app's life: its providers may have threads or exit
//! handlers of their own, and unloading code they still point at would end the app.

mod enchant;
mod hunspell;

use crate::{Engine, Found, MOST_GUESSES, Refusal};
use aspen_client_core::spelling::Chosen;
use icu_normalizer::ComposingNormalizerBorrowed;
use libloading::Library;
use std::borrow::Cow;
use std::ffi::{CStr, CString, c_void};
use std::path::{Path, PathBuf};
use url::Url;

/// The names Enchant 2's library is installed under; its soname has been one since 2.0.
const ENCHANT: &[&str] = &["libenchant-2.so.2"];

/// The names Hunspell's library is installed under, newest first. The C interface used here is in
/// every one of them.
const HUNSPELL: &[&str] = &[
    "libhunspell-1.7.so.0",
    "libhunspell-1.6.so.0",
    "libhunspell-1.5.so.0",
    "libhunspell-1.4.so.0",
    "libhunspell-1.3.so.0",
    "libhunspell.so.0",
    "libhunspell.so",
];

/// What the checkers are opened with.
#[derive(Clone, Debug)]
pub struct Setup {
    /// Where the system keeps Hunspell's dictionaries, first the ones that win
    /// ([`Setup::of_the_system`]).
    pub folders: Vec<PathBuf>,
    /// The file the words the reader taught Hunspell are kept in, one a line. Enchant keeps its
    /// own.
    pub learned: PathBuf,
    /// Where the libraries are looked for: the names the dynamic linker is asked for.
    pub enchant: Vec<PathBuf>,
    pub hunspell: Vec<PathBuf>,
}

impl Setup {
    /// The system's libraries, and the folders Hunspell's dictionaries are installed in: those
    /// `DICPATH` names, as Hunspell's own program reads it, then the reader's and the system's
    /// data directories' (`XDG_DATA_HOME`, `XDG_DATA_DIRS`), then where distributions put them.
    pub fn of_the_system(learned: PathBuf) -> Setup {
        let mut folders: Vec<PathBuf> = paths("DICPATH");
        let home = std::env::home_dir();
        let data_home = paths("XDG_DATA_HOME")
            .into_iter()
            .next()
            .or_else(|| Some(home?.join(".local/share")));
        let mut data = paths("XDG_DATA_DIRS");
        data.extend(["/usr/local/share".into(), "/usr/share".into()]);
        for data in data_home.into_iter().chain(data) {
            for folder in ["hunspell", "myspell", "myspell/dicts"] {
                let folder = data.join(folder);
                if !folders.contains(&folder) {
                    folders.push(folder);
                }
            }
        }
        Setup {
            folders,
            learned,
            enchant: ENCHANT.iter().map(PathBuf::from).collect(),
            hunspell: HUNSPELL.iter().map(PathBuf::from).collect(),
        }
    }
}

/// The absolute paths an environment variable lists; a relative one is ignored, as the XDG Base
/// Directory Specification says.
fn paths(variable: &str) -> Vec<PathBuf> {
    std::env::var_os(variable)
        .map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|path| path.is_absolute())
        .collect()
}

/// A checker in use.
pub struct Opened {
    pub engine: Box<dyn Engine>,
    pub found: Found,
}

/// Opens what `chosen` names for a reader of `languages`. `None` is a system without a checker;
/// a checker without a dictionary for the reader is one that checks nothing
/// ([`Found::dictionaries`]).
pub fn open(
    setup: &Setup,
    chosen: &Chosen,
    languages: &[String],
) -> Result<Option<Opened>, Refusal> {
    match chosen {
        Chosen::System => Ok(system(setup, languages)),
        Chosen::Library(url) => {
            let path = path_of(url)
                .filter(|path| path.is_file())
                .ok_or(Refusal::Gone)?;
            let library = load(&path).map_err(Refusal::Unloadable)?;
            if let Some(api) = enchant::Api::of(library) {
                return enchant::open(api, languages)
                    .map(Some)
                    .ok_or(Refusal::NotChecker);
            }
            let api = hunspell::Api::of(library).ok_or(Refusal::NotChecker)?;
            Ok(Some(hunspell::of_the_system(api, setup, languages)))
        }
        Chosen::Dictionaries(url) => {
            let folder = path_of(url)
                .filter(|path| path.is_dir())
                .ok_or(Refusal::Gone)?;
            let api = first_hunspell(setup).ok_or(Refusal::NoHunspell)?;
            hunspell::of_a_folder(api, setup, &folder, languages).map(Some)
        }
    }
}

/// The system's checker: Enchant where it has a dictionary for the reader, else Hunspell where it
/// does, else whichever is there at all, to be said so in Settings.
fn system(setup: &Setup, languages: &[String]) -> Option<Opened> {
    let checks = |opened: &Opened| !opened.found.dictionaries.is_empty();
    let enchant = setup
        .enchant
        .iter()
        .filter_map(|name| enchant::Api::of(load(name).ok()?))
        .find_map(|api| enchant::open(api, languages));
    if enchant.as_ref().is_some_and(checks) {
        return enchant;
    }
    let hunspell = first_hunspell(setup).map(|api| hunspell::of_the_system(api, setup, languages));
    if hunspell.as_ref().is_some_and(checks) {
        return hunspell;
    }
    enchant.or(hunspell)
}

fn first_hunspell(setup: &Setup) -> Option<hunspell::Api> {
    setup
        .hunspell
        .iter()
        .find_map(|name| hunspell::Api::of(load(name).ok()?))
}

/// The path a `file:` URL names.
fn path_of(url: &str) -> Option<PathBuf> {
    let url = Url::parse(url).ok()?;
    (url.scheme() == "file").then(|| url.to_file_path().ok())?
}

/// Opens a library for the app's life, or the system's reason it would not.
fn load(name: &Path) -> Result<&'static Library, String> {
    // SAFETY: opening a library runs its initializers. These are a spell checker the system
    // installed, or a file the reader picked to be one.
    match unsafe { Library::new(name) } {
        Ok(library) => Ok(Box::leak(Box::new(library))),
        Err(error) => {
            // The linker's own words are the error's cause, and begin with the file's name.
            let said = std::error::Error::source(&error)
                .map_or_else(|| error.to_string(), ToString::to_string);
            log::debug!("{} was not opened: {said}", name.display());
            let named = format!("{}: ", name.display());
            Err(said.strip_prefix(&named).unwrap_or(&said).to_owned())
        }
    }
}

/// The file the library holding `function` was loaded from.
fn loaded_from(function: *const c_void) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    let mut info = std::mem::MaybeUninit::<libc::Dl_info>::zeroed();
    // SAFETY: `dladdr` reads only the address's value and fills `info` where it returns nonzero,
    // with a name the linker keeps while the library is open, which is for good.
    let name = unsafe {
        if libc::dladdr(function, info.as_mut_ptr()) == 0 {
            return None;
        }
        let name = info.assume_init().dli_fname;
        if name.is_null() {
            return None;
        }
        CStr::from_ptr(name)
    };
    let path = Path::new(std::ffi::OsStr::from_bytes(name.to_bytes()));
    Some(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned()))
}

/// `word` as dictionaries write it: composed, without the soft hyphens that only say where a line
/// may break.
fn composed(word: &str) -> String {
    ComposingNormalizerBorrowed::new_nfc()
        .normalize(word)
        .replace('\u{AD}', "")
}

/// The ways to ask after `word`: as written, then with the straight apostrophe, the only one many
/// dictionaries hold.
fn spellings(word: &str) -> impl Iterator<Item = Cow<'_, str>> {
    let straight = word
        .contains('\u{2019}')
        .then(|| Cow::Owned(word.replace('\u{2019}', "'")));
    std::iter::once(Cow::Borrowed(word)).chain(straight)
}

/// What `word` may have been meant to be, asking each dictionary through `ask`, at most
/// [`MOST_GUESSES`]. Their guesses are taken in turns, each once, so the first dictionary does not
/// crowd out the language the word was meant in. They are asked with the straight apostrophe, and
/// the word's own is put back.
fn guesses<D>(
    word: &str,
    dictionaries: impl Iterator<Item = D>,
    ask: impl Fn(D, &str) -> Vec<String>,
) -> Vec<String> {
    let asked = word.replace('\u{2019}', "'");
    let of_each: Vec<Vec<String>> = dictionaries
        .map(|dictionary| ask(dictionary, &asked))
        .collect();
    let mut taken: Vec<String> = Vec::new();
    for place in 0..MOST_GUESSES {
        for guess in of_each.iter().filter_map(|guesses| guesses.get(place)) {
            let guess = if word.contains('\u{2019}') {
                guess.replace('\'', "\u{2019}")
            } else {
                guess.clone()
            };
            if !taken.contains(&guess) {
                taken.push(guess);
            }
        }
    }
    taken.truncate(MOST_GUESSES);
    taken
}

/// A path as a library that takes C strings is given it; `None` for one holding a NUL, which no
/// file's path does.
fn c_path(path: &Path) -> Option<CString> {
    use std::os::unix::ffi::OsStrExt as _;
    CString::new(path.as_os_str().as_bytes()).ok()
}
