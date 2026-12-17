//! What the desktop decides of the capture helper (`client/packages/desktop/native/capture`), a
//! process of its own that sends what it captures straight to the voice server: the replies it
//! writes, what its last listing lets the app ask it to start, and the Linux game audio picker's
//! choice. The Electron shell decides the same (`captureReplies.ts`, `captureKinds.ts`, and the
//! app's `gameCapture.ts`), and `spec/game_capture_vectors.json` holds the two to the same cases.
//! The helper's requests are documented at the top of its `main.rs`.

use serde::{Deserialize, Serialize};

/// One thing a capture kind can be pointed at, as its source's own window list names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureTarget {
    pub name: String,
    /// The value the source's window setting takes to capture it.
    pub value: String,
}

/// An application playing sound, as the helper lists them on Linux (from PipeWire).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioTarget {
    /// The application's name; empty when it gave none.
    pub name: String,
    pub pid: Option<u32>,
    /// The audio source's settings that capture it, passed back to the helper as they came.
    pub settings: serde_json::Value,
}

/// An audio source: pointed at a captured window's application through `property` when
/// `targets` is absent, otherwise at one of `targets`, chosen on its own. An empty `kind` is the
/// sound the picture's own source makes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioKind {
    pub kind: String,
    pub property: String,
    pub targets: Option<Vec<AudioTarget>>,
}

/// A libobs capture kind the helper offers, and what it can be pointed at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaptureKind {
    /// The libobs source id, such as `game_capture`.
    pub kind: String,
    /// The setting that names the window.
    pub property: String,
    pub targets: Vec<CaptureTarget>,
    /// The audio source for the captured window's application, where the platform has one.
    pub audio: Option<AudioKind>,
}

/// A line the helper writes on its reply pipe: the reply to the request whose `id` it carries,
/// or `Ended`, which it writes unasked when the running capture ends on its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Reply {
    Kinds {
        id: u64,
        kinds: Vec<CaptureKind>,
        application_audio: Option<AudioKind>,
        /// Whether the helper can capture a picture at all (a build with libobs).
        pictures: bool,
    },
    Done {
        id: u64,
        /// The libobs encoder a started picture goes through; a picture's start alone has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        encoder: Option<String>,
        /// The capture connection's answer, which a start and an `answer` carry.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
    },
    Failed {
        id: u64,
        reason: String,
    },
    Ended {
        reason: String,
    },
}

impl Reply {
    /// The reply a line holds, or `None` for a line that is not one. The helper keeps its pipe
    /// for replies, but a line from anything else that reaches it costs a log entry, not the
    /// helper.
    pub fn parse(line: &str) -> Option<Reply> {
        serde_json::from_str(line).ok()
    }
}

/// What the app may show and start: the capture kinds, the applications whose sound can be
/// captured alone (Linux, where the picture is the app's own share), and in a development build
/// a clip to test with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalogue {
    pub kinds: Vec<CaptureKind>,
    pub application_audio: Option<AudioKind>,
    /// A media file to capture as a test pattern, named by `ASPEN_TEST_MEDIA` in a development
    /// build, offered only by a helper that captures pictures.
    pub test_media: Option<String>,
}

impl Catalogue {
    /// The catalogue of a listing, with `test_media` the clip the app would offer: kept only
    /// where the helper captures pictures, since the test pattern is one.
    pub fn of(
        kinds: Vec<CaptureKind>,
        application_audio: Option<AudioKind>,
        pictures: bool,
        test_media: Option<String>,
    ) -> Catalogue {
        Catalogue {
            kinds,
            application_audio,
            test_media: test_media.filter(|_| pictures),
        }
    }

    /// Whether the share menu offers a game: where something can be captured as one (a capture
    /// kind, or an application's sound to go with the screen), and always in a development build,
    /// as the TypeScript client's `ShareControl` decides.
    pub fn offers_games(&self, development: bool) -> bool {
        !self.kinds.is_empty() || self.application_audio.is_some() || development
    }
}

/// The kind of the development test pattern: libobs's media source, playing one file.
pub const TEST_PATTERN_KIND: &str = "ffmpeg_source";

/// What the helper may be asked to start: only sources its last listing offered, so nothing can
/// have libobs open a source of any other kind (a browser source, a file, a camera). Before a
/// listing, nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offered {
    /// The picture kinds listed.
    video: Vec<String>,
    /// The audio kinds listed beside a picture kind, for its window's application.
    window_audio: Vec<String>,
    /// The audio kind listed for an application's sound alone.
    application_audio: Option<String>,
    /// The file the test pattern plays, when the app offers one.
    test_media: Option<String>,
}

impl Offered {
    pub fn of(catalogue: &Catalogue) -> Offered {
        Offered {
            video: catalogue
                .kinds
                .iter()
                .map(|kind| kind.kind.clone())
                .collect(),
            window_audio: catalogue
                .kinds
                .iter()
                .filter_map(|kind| Some(kind.audio.as_ref()?.kind.clone()))
                .collect(),
            application_audio: catalogue
                .application_audio
                .as_ref()
                .map(|audio| audio.kind.clone()),
            test_media: catalogue.test_media.clone(),
        }
    }

    /// Whether a picture's capture (and its sound, `audio`'s kind) was offered: a listed picture
    /// kind with a listed audio kind, or the test pattern playing the very file offered, with its
    /// own sound.
    pub fn start(&self, kind: &str, settings: Option<&str>, audio: Option<&str>) -> bool {
        if let Some(file) = &self.test_media
            && kind == TEST_PATTERN_KIND
        {
            return plays_file(settings, file) && audio.is_none_or(str::is_empty);
        }
        self.video.iter().any(|offered| offered == kind)
            && audio.is_none_or(|audio| self.window_audio.iter().any(|offered| offered == audio))
    }

    /// Whether a capture of one application's sound alone, of `kind`, was offered.
    pub fn audio(&self, kind: &str) -> bool {
        self.application_audio.as_deref() == Some(kind)
    }
}

/// Whether `settings`, a source's settings as JSON, play `file`.
fn plays_file(settings: Option<&str>, file: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(settings.unwrap_or("{}"))
        .is_ok_and(|settings| settings["local_file"].as_str() == Some(file))
}

/// How often the game dialog lists the applications playing sound again while it is open.
pub const AUDIO_REFRESH: std::time::Duration = std::time::Duration::from_millis(500);

/// The audio choice that sends no application's sound.
pub const NO_AUDIO: &str = "none";

/// A key naming one application across listings: its process, or its name where it gave no
/// process id, as the helper groups them.
pub fn audio_target_key(target: &AudioTarget) -> String {
    match target.pid {
        Some(pid) => format!("pid:{pid}"),
        None => format!("name:{}", target.name),
    }
}

/// Which application's sound is selected, and whether the sharer picked it themself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioChoice {
    pub key: String,
    pub chosen: bool,
}

impl Default for AudioChoice {
    fn default() -> Self {
        AudioChoice {
            key: NO_AUDIO.to_owned(),
            chosen: false,
        }
    }
}

impl AudioChoice {
    /// The selection once the applications playing sound are listed again. Until the sharer
    /// picks, the only application playing is preselected, being the likely game, and none when
    /// several or none play. A pick stands while its application is listed and falls to no
    /// audio when it goes, rather than moving to some other application's sound.
    pub fn refreshed(&self, targets: &[AudioTarget]) -> AudioChoice {
        if !self.chosen {
            return AudioChoice {
                key: match targets {
                    [only] => audio_target_key(only),
                    _ => NO_AUDIO.to_owned(),
                },
                chosen: false,
            };
        }
        let listed = self.key == NO_AUDIO
            || targets
                .iter()
                .any(|target| audio_target_key(target) == self.key);
        if listed {
            self.clone()
        } else {
            AudioChoice {
                key: NO_AUDIO.to_owned(),
                chosen: true,
            }
        }
    }

    /// The application chosen, among `targets`; `None` for no audio.
    pub fn of<'a>(&self, targets: &'a [AudioTarget]) -> Option<&'a AudioTarget> {
        targets
            .iter()
            .find(|target| audio_target_key(target) == self.key)
    }
}

/// How an application playing sound is named in the picker: by its name, else by its process,
/// else as unnamed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplicationLabel {
    Name(String),
    Process(u32),
    Unnamed,
}

impl ApplicationLabel {
    pub fn of(target: &AudioTarget) -> ApplicationLabel {
        let name = target.name.trim();
        if !name.is_empty() {
            ApplicationLabel::Name(name.to_owned())
        } else if let Some(pid) = target.pid {
            ApplicationLabel::Process(pid)
        } else {
            ApplicationLabel::Unnamed
        }
    }
}

#[cfg(test)]
mod tests;
