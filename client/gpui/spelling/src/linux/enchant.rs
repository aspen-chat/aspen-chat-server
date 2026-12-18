//! Enchant 2, through the C interface of its `enchant.h`. Every string goes over with its length.

use super::{Opened, composed, guesses, loaded_from, spellings};
use crate::{Checker, Engine, Found, MOST_GUESSES};
use aspen_client_core::spelling::{Passage, dictionaries, writes_in};
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_int, c_void};

/// Enchant's opaque `EnchantBroker` and `EnchantDict`.
type Broker = c_void;
type Dict = c_void;

type Describe =
    unsafe extern "C" fn(*const c_char, *const c_char, *const c_char, *const c_char, *mut c_void);

/// The functions used, as `enchant.h` declares them.
#[derive(Clone, Copy)]
pub struct Api {
    version: unsafe extern "C" fn() -> *const c_char,
    broker_init: unsafe extern "C" fn() -> *mut Broker,
    broker_free: unsafe extern "C" fn(*mut Broker),
    list_dicts: unsafe extern "C" fn(*mut Broker, Describe, *mut c_void),
    request_dict: unsafe extern "C" fn(*mut Broker, *const c_char) -> *mut Dict,
    free_dict: unsafe extern "C" fn(*mut Broker, *mut Dict),
    check: unsafe extern "C" fn(*mut Dict, *const c_char, isize) -> c_int,
    suggest: unsafe extern "C" fn(*mut Dict, *const c_char, isize, *mut usize) -> *mut *mut c_char,
    free_strings: unsafe extern "C" fn(*mut Dict, *mut *mut c_char),
    add: unsafe extern "C" fn(*mut Dict, *const c_char, isize),
}

impl Api {
    /// `None` where the library lacks any of them, being something else.
    pub fn of(library: &'static Library) -> Option<Api> {
        // SAFETY: the types are those `enchant.h` declares for these names, the same in every
        // release of the soname.
        unsafe {
            Some(Api {
                version: *library.get(b"enchant_get_version\0").ok()?,
                broker_init: *library.get(b"enchant_broker_init\0").ok()?,
                broker_free: *library.get(b"enchant_broker_free\0").ok()?,
                list_dicts: *library.get(b"enchant_broker_list_dicts\0").ok()?,
                request_dict: *library.get(b"enchant_broker_request_dict\0").ok()?,
                free_dict: *library.get(b"enchant_broker_free_dict\0").ok()?,
                check: *library.get(b"enchant_dict_check\0").ok()?,
                suggest: *library.get(b"enchant_dict_suggest\0").ok()?,
                free_strings: *library.get(b"enchant_dict_free_string_list\0").ok()?,
                add: *library.get(b"enchant_dict_add\0").ok()?,
            })
        }
    }
}

struct Enchant {
    api: Api,
    broker: *mut Broker,
    /// By name, in the reader's order.
    dicts: Vec<(String, *mut Dict)>,
}

/// Enchant with its dictionaries for a reader of `languages`; `None` where it makes no broker.
pub fn open(api: Api, languages: &[String]) -> Option<Opened> {
    // SAFETY: the version is a string of the library's own, and the broker is freed on drop.
    let (version, broker) = unsafe {
        let version = (api.version)();
        let version = if version.is_null() {
            String::new()
        } else {
            CStr::from_ptr(version).to_string_lossy().into_owned()
        };
        (version, (api.broker_init)())
    };
    if broker.is_null() {
        return None;
    }
    let mut enchant = Enchant {
        api,
        broker,
        dicts: Vec::new(),
    };
    for name in dictionaries(languages, &enchant.names()) {
        let Ok(tag) = CString::new(name.as_str()) else {
            continue;
        };
        // SAFETY: the broker is live, and a dictionary it gives is freed on drop.
        let dict = unsafe { (api.request_dict)(broker, tag.as_ptr()) };
        if dict.is_null() {
            log::warn!("Enchant lists a dictionary of {name} and gives none");
        } else {
            enchant.dicts.push((name, dict));
        }
    }
    let found = Found {
        checker: Checker::Enchant { version },
        library: loaded_from(api.broker_init as *const c_void),
        dictionaries: enchant.dicts.iter().map(|(name, _)| name.clone()).collect(),
        folder: None,
    };
    Some(Opened {
        engine: Box::new(enchant),
        found,
    })
}

impl Enchant {
    /// The languages Enchant has dictionaries of.
    fn names(&self) -> Vec<String> {
        unsafe extern "C" fn note(
            tag: *const c_char,
            _provider: *const c_char,
            _description: *const c_char,
            _file: *const c_char,
            names: *mut c_void,
        ) {
            // SAFETY: Enchant gives a string for the call's length and the pointer it was given,
            // which is the list below.
            unsafe {
                if !tag.is_null()
                    && let Ok(tag) = CStr::from_ptr(tag).to_str()
                {
                    (*names.cast::<Vec<String>>()).push(tag.to_owned());
                }
            }
        }
        let mut names: Vec<String> = Vec::new();
        // SAFETY: the callback is called only before this returns, with the pointer given here.
        unsafe { (self.api.list_dicts)(self.broker, note, (&raw mut names).cast()) };
        names
    }

    fn is_wrong(&self, word: &str) -> bool {
        let word = composed(word);
        let mut asked = false;
        for (name, dict) in &self.dicts {
            if !writes_in(name, &word) {
                continue;
            }
            for spelling in spellings(&word) {
                // SAFETY: the dictionary is live, and the word goes with its length.
                let answer = unsafe {
                    (self.api.check)(
                        *dict,
                        spelling.as_ptr().cast(),
                        spelling.len().cast_signed(),
                    )
                };
                // Zero is a word it holds, above zero one it does not, below zero a failure.
                match answer {
                    0 => return false,
                    1.. => asked = true,
                    _ => log::debug!("Enchant failed to check a word in {name}"),
                }
            }
        }
        asked
    }

    fn guesses_of(&self, dict: *mut Dict, word: &str) -> Vec<String> {
        let mut count = 0_usize;
        // SAFETY: the dictionary is live and the word goes with its length; the list holds
        // `count` strings and is freed by the function that goes with it.
        unsafe {
            let list = (self.api.suggest)(
                dict,
                word.as_ptr().cast(),
                word.len().cast_signed(),
                &raw mut count,
            );
            if list.is_null() {
                return Vec::new();
            }
            let guesses = (0..count.min(MOST_GUESSES))
                .map(|place| *list.add(place))
                .take_while(|guess| !guess.is_null())
                .filter_map(|guess| Some(CStr::from_ptr(guess).to_str().ok()?.to_owned()))
                .collect();
            (self.api.free_strings)(dict, list);
            guesses
        }
    }
}

impl Engine for Enchant {
    fn reads_the_line(&self) -> bool {
        false
    }

    fn wrong(&mut self, passage: &Passage) -> Vec<bool> {
        passage.written().map(|word| self.is_wrong(word)).collect()
    }

    fn guesses(&mut self, passage: &Passage) -> Vec<String> {
        let Some(word) = passage.written().next().map(composed) else {
            return Vec::new();
        };
        let dicts = self.dicts.iter().filter(|(name, _)| writes_in(name, &word));
        guesses(&word, dicts, |(_, dict), word| self.guesses_of(*dict, word))
    }

    /// Adds the word to the reader's personal list of the first dictionary it could be of, which
    /// the other programs using Enchant read too.
    fn learn(&mut self, word: &str) {
        let word = composed(word);
        if let Some((_, dict)) = self.dicts.iter().find(|(name, _)| writes_in(name, &word)) {
            // SAFETY: the dictionary is live, and the word goes with its length.
            unsafe { (self.api.add)(*dict, word.as_ptr().cast(), word.len().cast_signed()) };
        }
    }
}

impl Drop for Enchant {
    fn drop(&mut self) {
        // SAFETY: each was given by the broker and is used no more; the broker goes last.
        unsafe {
            for (_, dict) in self.dicts.drain(..) {
                (self.api.free_dict)(self.broker, dict);
            }
            (self.api.broker_free)(self.broker);
        }
    }
}
