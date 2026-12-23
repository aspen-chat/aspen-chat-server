//! Listing what a binary of the GPUI client ships, from its build script: the crates it is built
//! from (`cargo metadata --locked`, normal dependencies alone, since build scripts and development
//! dependencies ship nothing), and the files the app's crates build in that no package manager
//! records for Cargo (the fonts, the icons, the emoji data, the sounds).
//!
//! It fails, and so fails the build, when it cannot list everything: no `cargo`, a package with
//! neither a licence file nor a standard text for its licence, or a file it names that is gone.

use crate::helpers::Helper;
use crate::license_files::license_files;
use crate::{Attributions, LicenseFile, Package, Part, PartKind, SourceArchive};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// How deep into a crate's directory licence files are looked for, which reaches the licences
/// of the C sources crates vendor (`libwebp-sys/vendor/COPYING`).
const CRATE_DEPTH: usize = 3;

/// zypak's own version in the Flatpak's base app, at the commit
/// `client/packages/desktop/sources.json` pins, as the Electron app's attributions name it
/// (`client/packages/app/attributions/native.ts`, which `scripts/check_lockstep.py zypak` holds
/// this to).
const ZYPAK_VERSION: &str = "693a71c5ffa8";

/// What the desktop apps ship from OBS Studio's release, from the repository's root: one list the
/// TypeScript client's attributions read too (`native.ts`).
pub const OBS_LIST: &str = "client/packages/app/attributions/obs.json";

/// What the notices beside the library call WebRTC itself, as its own licence generator does.
const WEBRTC: &str = "webrtc";

/// The crate that links CEF's library, which is Chromium.
const CEF_CRATE: &str = "cef-dll-sys";

/// Where the paths below are, from the GPUI workspace.
struct Places {
    /// `client/gpui`.
    workspace: PathBuf,
    /// The repository's root.
    repository: PathBuf,
    /// The standard licence texts both clients share (`client/packages/app/attributions/spdx`).
    spdx: PathBuf,
    /// The licence texts both clients keep for what no package manager records
    /// (`client/packages/app/attributions/texts`), each named for its library first.
    native_texts: PathBuf,
    /// The Electron app's packaging (`client/packages/desktop`): the source archives the
    /// downloads site mirrors (`sources.json`) and where it is (`downloads.json`).
    desktop: PathBuf,
}

impl Places {
    fn new(workspace: &Path) -> Places {
        let workspace = workspace.to_owned();
        let repository = workspace.join("../..");
        Places {
            spdx: repository.join("client/packages/app/attributions/spdx"),
            native_texts: repository.join("client/packages/app/attributions/texts"),
            desktop: repository.join("client/packages/desktop"),
            workspace,
            repository,
        }
    }
}

/// What a binary ships, by part.
pub struct Shipped<'a> {
    /// The binary's package: its crates are the app's.
    pub app: &'a str,
    /// Whether the app plays the sounds of the Aspen Sound Effects Pack (the desktop's calls).
    pub sounds: bool,
    /// The system the binary is built for, as Cargo names it (`CARGO_CFG_TARGET_OS`), which
    /// decides whether the faces the app falls back to are listed
    /// ([`draws_fallback_fonts`](crate::draws_fallback_fonts)).
    pub target_os: &'a str,
    /// Whether the app offers to download Cisco's build of OpenH264 (Linux's, `aspen_gpui::h264`),
    /// whose licence asks its text be shown where licensing information is.
    pub openh264: bool,
    /// The notices of Google's WebRTC and what is built into it, where the app links it
    /// (`client/gpui/webrtc/library.rs`): the `notices.json` `scripts/webrtc_build.py` writes
    /// beside the library, checked there against what the library was compiled from.
    pub webrtc: Option<&'a Path>,
    /// The programs shipped beside the app ([`crate::helpers`]), whose crates are listed as
    /// [`PartKind::Desktop`].
    pub beside: &'a [Helper],
    /// Whether a package of the build (the Linux Flatpak) carries zypak, from the Electron app's
    /// Flatpak base app, which its browser helper runs through.
    pub zypak: bool,
    /// Whether the build carries OBS Studio's release for its capture helper (the macOS bundle,
    /// `desktop/macos/bundle.py`), whose files [`OBS_LIST`] lists by `target_os`.
    pub obs: bool,
}

/// What the build script tells Cargo, to run it again when what it read changes.
pub struct Listed {
    pub attributions: Attributions,
    /// Every file and directory read, for `cargo::rerun-if-changed`.
    pub read: Vec<PathBuf>,
    /// The version of each crate the binary is built from, by name (the newest where several
    /// are).
    pub versions: HashMap<String, String>,
}

/// Lists what `shipped` ships on `target`, from the workspace at `workspace` (`client/gpui`),
/// with `cargo` the build's own Cargo.
pub fn list(
    cargo: &Path,
    workspace: &Path,
    target: &str,
    shipped: &Shipped,
) -> Result<Listed, String> {
    let places = Places::new(workspace);
    let metadata = metadata(cargo, &places.workspace, target)?;
    let mut texts = Texts::default();
    let mut read = vec![places.workspace.join("Cargo.lock"), places.spdx.clone()];
    let (app_crates, versions) = crates(&metadata, &places, &[shipped.app])?;
    let mut app = app_crates;
    app.extend(assets(&places, shipped.sounds, &mut read)?);
    if crate::draws_fallback_fonts(shipped.target_os) {
        app.extend(fallback_fonts(&places, &mut read)?);
    }
    if shipped.openh264 {
        let dir = places.workspace.join("media/openh264");
        read.push(dir.clone());
        app.push(Found {
            name: "OpenH264 Video Codec provided by Cisco Systems, Inc.".to_owned(),
            // The release is whichever the reader's device downloads or its system installed.
            version: None,
            license: "BSD-2-Clause".to_owned(),
            url: Some("https://www.openh264.org".to_owned()),
            dir,
            depth: 0,
            // Cisco's text for its binary: the BSD licence and the patent licence's conditions.
            declared: Some("BINARY_LICENSE.txt".to_owned()),
        });
    }
    let mut parts = vec![(PartKind::App, app)];
    let mut desktop = Vec::new();
    for helper in shipped.beside {
        let workspace = places.repository.join(&helper.workspace);
        let found = if canonical(&workspace)? == canonical(&places.workspace)? {
            crates(&metadata, &places, &[helper.package.as_str()])?.0
        } else {
            read.push(workspace.join("Cargo.lock"));
            let theirs = metadata_of_helper(cargo, &workspace, target)?;
            crates(&theirs, &places, &[helper.package.as_str()])?.0
        };
        desktop.extend(found);
    }
    if shipped.zypak {
        desktop.push(zypak(&places, &mut read));
    }
    // A crate two helpers are built from is listed once.
    desktop.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    desktop.dedup_by(|a, b| (&a.name, &a.version) == (&b.name, &b.version));
    // A helper that links CEF ships Chromium, whose notices ship beside the app.
    let chromium = desktop.iter().any(|found| found.name == CEF_CRATE);
    let mut obs = if shipped.obs {
        obs_packages(&places, shipped.target_os, &mut texts, &mut read)?
    } else {
        Vec::new()
    };
    if !desktop.is_empty() || !obs.is_empty() {
        parts.push((PartKind::Desktop, desktop));
    }
    let mut webrtc = match shipped.webrtc {
        Some(notices) => webrtc_packages(notices, &mut texts, &mut read)?,
        None => Vec::new(),
    };
    let parts = parts
        .into_iter()
        .map(|(kind, found)| {
            let mut packages = found
                .into_iter()
                .map(|found| attribute(found, &places, &mut texts))
                .collect::<Result<Vec<_>, _>>()?;
            match kind {
                PartKind::App => packages.append(&mut webrtc),
                PartKind::Desktop => {
                    if chromium {
                        packages.push(chromium_package());
                    }
                    packages.append(&mut obs);
                }
            }
            packages.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
            Ok(Part { kind, packages })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Listed {
        attributions: Attributions {
            parts,
            texts: texts.list,
        },
        read,
        versions,
    })
}

/// A package found to ship, before its texts are read.
struct Found {
    name: String,
    version: Option<String>,
    license: String,
    url: Option<String>,
    dir: PathBuf,
    depth: usize,
    /// The file the package's manifest names as its licence, which may lie deeper than `depth`.
    declared: Option<String>,
}

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<MetadataPackage>,
    workspace_members: Vec<String>,
    resolve: Resolve,
}

#[derive(Deserialize)]
struct MetadataPackage {
    id: String,
    name: String,
    version: String,
    license: Option<String>,
    license_file: Option<String>,
    repository: Option<String>,
    homepage: Option<String>,
    manifest_path: PathBuf,
    /// `None` for a package at a path: the workspace's own, Aspen's beside it, and the forks.
    source: Option<String>,
}

#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    id: String,
    deps: Vec<NodeDep>,
}

#[derive(Deserialize)]
struct NodeDep {
    pkg: String,
    dep_kinds: Vec<DepKind>,
}

#[derive(Deserialize)]
struct DepKind {
    /// `None` for a normal dependency, else `dev` or `build`.
    kind: Option<String>,
}

/// The metadata of a helper's own workspace. Building the app fetches none of its crates, so a
/// checkout that has not built the helper is told how to fetch them.
fn metadata_of_helper(cargo: &Path, workspace: &Path, target: &str) -> Result<Metadata, String> {
    metadata(cargo, workspace, target).map_err(|error| {
        format!(
            "{error}\nIf its crates are not downloaded yet: cargo fetch --locked --manifest-path {}",
            workspace.join("Cargo.toml").display()
        )
    })
}

fn metadata(cargo: &Path, workspace: &Path, target: &str) -> Result<Metadata, String> {
    let output = std::process::Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--locked", "--offline"])
        .arg("--manifest-path")
        .arg(workspace.join("Cargo.toml"))
        .args(["--filter-platform", target])
        .output()
        .map_err(|error| format!("could not run {}: {error}", cargo.display()))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("cargo metadata's answer does not read: {error}"))
}

/// The crates `roots` are built from, but Aspen's own: the workspace's members and the crates
/// of this repository they name by path, other than the forks of others' crates in
/// `client/gpui/forks`. With the version of every crate reached, Aspen's among them.
fn crates(
    metadata: &Metadata,
    places: &Places,
    roots: &[&str],
) -> Result<(Vec<Found>, HashMap<String, String>), String> {
    let by_id = metadata
        .packages
        .iter()
        .map(|package| (package.id.as_str(), package))
        .collect::<HashMap<_, _>>();
    let nodes = metadata
        .resolve
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect::<HashMap<_, _>>();
    let mut pending = metadata
        .workspace_members
        .iter()
        .filter(|id| {
            by_id
                .get(id.as_str())
                .is_some_and(|package| roots.contains(&package.name.as_str()))
        })
        .map(String::as_str)
        .collect::<Vec<_>>();
    if pending.len() != roots.len() {
        return Err(format!("the workspace lacks one of {}", roots.join(", ")));
    }
    let mut reached = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if !reached.insert(id) {
            continue;
        }
        for dep in nodes.get(id).map_or(&[][..], |node| &node.deps[..]) {
            if dep.dep_kinds.iter().any(|kind| kind.kind.is_none()) {
                pending.push(&dep.pkg);
            }
        }
    }
    let repository = canonical(&places.repository)?;
    let forks = canonical(&places.workspace.join("forks"))?;
    let mut versions = HashMap::new();
    let mut found = Vec::new();
    for id in reached {
        let package = by_id.get(id).ok_or(format!(
            "cargo metadata names {id} but does not describe it"
        ))?;
        versions
            .entry(package.name.clone())
            .and_modify(|kept: &mut String| {
                if version_key(&package.version) > version_key(kept) {
                    kept.clone_from(&package.version);
                }
            })
            .or_insert_with(|| package.version.clone());
        let dir = package
            .manifest_path
            .parent()
            .ok_or(format!("{} has no directory", package.name))?
            .to_owned();
        if package.source.is_none() {
            let at = canonical(&dir)?;
            if at.starts_with(&repository) && !at.starts_with(&forks) {
                continue;
            }
        }
        found.push(Found {
            name: package.name.clone(),
            version: Some(package.version.clone()),
            license: package.license.clone().unwrap_or_default(),
            url: package.repository.clone().or(package.homepage.clone()),
            dir,
            depth: CRATE_DEPTH,
            declared: package.license_file.clone(),
        });
    }
    Ok((found, versions))
}

/// A version's numbers, for choosing the newest of several of one crate.
fn version_key(version: &str) -> Vec<u64> {
    version
        .split(['.', '-', '+'])
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    path.canonicalize()
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// What the app's crates build in from outside Cargo, each read where the build reads it.
fn assets(places: &Places, sounds: bool, read: &mut Vec<PathBuf>) -> Result<Vec<Found>, String> {
    let fonts = places.workspace.join("fonts");
    let fonts_manifest = read_json(&fonts.join("manifest.json"), read)?;
    let fonts_commit = string_at(&fonts_manifest, &["commit"], &fonts)?;
    let fonts_repository = string_at(&fonts_manifest, &["repository"], &fonts)?;
    let icons = places.workspace.join("icons");
    let icons_manifest = read_json(&icons.join("manifest.json"), read)?;
    let emoji = places
        .repository
        .join("client/packages/app/node_modules/emoji-picker-react");
    let emoji_package = read_json(&emoji.join("package.json"), read)?;
    let font = |name: &str, dir: &str| Found {
        name: name.to_owned(),
        version: Some(fonts_commit.chars().take(12).collect()),
        license: "OFL-1.1".to_owned(),
        url: Some(format!("https://github.com/{fonts_repository}")),
        dir: fonts.join(dir),
        depth: 0,
        // google/fonts names each family's licence after the licence, not as a licence file.
        declared: Some("OFL.txt".to_owned()),
    };
    let mut found = vec![
        font("Inclusive Sans", "inclusivesans"),
        font("Intel One Mono", "intelonemono"),
        Found {
            name: "Phosphor Icons".to_owned(),
            version: Some(string_at(&icons_manifest, &["version"], &icons)?),
            license: "MIT".to_owned(),
            url: Some(format!(
                "https://github.com/{}",
                string_at(&icons_manifest, &["repository"], &icons)?
            )),
            dir: icons.clone(),
            depth: 0,
            declared: None,
        },
        Found {
            name: "emoji-picker-react".to_owned(),
            version: Some(string_at(&emoji_package, &["version"], &emoji)?),
            license: string_at(&emoji_package, &["license"], &emoji)?,
            url: Some(string_at(&emoji_package, &["repository", "url"], &emoji)?),
            dir: emoji,
            depth: 0,
            declared: None,
        },
    ];
    if sounds {
        found.push(Found {
            name: "Aspen Sound Effects Pack".to_owned(),
            version: None,
            license: "CC-BY-SA-4.0".to_owned(),
            url: Some("https://creativecommons.org/licenses/by-sa/4.0/".to_owned()),
            dir: places.repository.join(
                "client/packages/app/src/features/notifications/sounds/aspen-sound-effects-pack",
            ),
            depth: 0,
            declared: None,
        });
    }
    read.extend(found.iter().map(|found| found.dir.clone()));
    Ok(found)
}

/// Chromium, as the Electron app's attributions list it (`client/packages/app/attributions/
/// plugin.ts`): with no version of its own, since it is whichever CEF's release carries, and no
/// texts, since its notices are megabytes and ship beside the app
/// ([`crate::CHROMIUM_NOTICES`]).
fn chromium_package() -> Package {
    Package {
        name: "Chromium".to_owned(),
        version: None,
        license: "BSD-3-Clause AND others".to_owned(),
        url: Some("https://www.chromium.org".to_owned()),
        texts: Vec::new(),
        standard_text: false,
        chromium: true,
        bundled_in: None,
        sources: Vec::new(),
    }
}

/// What `scripts/webrtc_build.py` writes of a library's notices.
#[derive(Deserialize)]
struct WebrtcNotices {
    milestone: String,
    libraries: Vec<WebrtcLibrary>,
}

#[derive(Deserialize)]
struct WebrtcLibrary {
    name: String,
    text: String,
}

/// WebRTC and each library built into it, as the notices at `path` list them. Only WebRTC has a
/// version, its milestone, which pins every other's; none declares its licence but by its text.
fn webrtc_packages(
    path: &Path,
    texts: &mut Texts,
    read: &mut Vec<PathBuf>,
) -> Result<Vec<Package>, String> {
    let notices = read_json(path, read)?;
    let notices: WebrtcNotices =
        serde_json::from_value(notices).map_err(|error| format!("{}: {error}", path.display()))?;
    if !notices
        .libraries
        .iter()
        .any(|library| library.name == WEBRTC)
    {
        return Err(format!("{} lacks {WEBRTC} itself", path.display()));
    }
    notices
        .libraries
        .into_iter()
        .map(|library| {
            if library.text.trim().is_empty() {
                return Err(format!("{}: {} has no text", path.display(), library.name));
            }
            let itself = library.name == WEBRTC;
            Ok(Package {
                version: itself.then(|| notices.milestone.clone()),
                license: String::new(),
                url: itself.then(|| "https://webrtc.org".to_owned()),
                texts: vec![LicenseFile {
                    file: library.name.clone(),
                    text: texts.add(&library.text),
                }],
                name: library.name,
                standard_text: false,
                chromium: false,
                bundled_in: None,
                sources: Vec::new(),
            })
        })
        .collect()
}

/// [`OBS_LIST`] as its file has it.
#[derive(Deserialize)]
struct ObsList {
    /// The OBS Studio release the list is of.
    version: String,
    libraries: Vec<ObsLibrary>,
}

#[derive(Deserialize)]
struct ObsLibrary {
    name: String,
    license: String,
    url: String,
    /// Files of [`Places::native_texts`].
    texts: Vec<String>,
    /// Whether its version is whatever the release carries.
    bundled: bool,
    /// The releases, by `target_os`, whose files carry it.
    systems: Vec<String>,
    /// Archives of `sources.json`'s `obs` group.
    #[serde(default)]
    sources: Vec<String>,
}

/// A group of the source archives the downloads site mirrors (`sources.json`).
#[derive(Deserialize)]
struct SourceGroup {
    version: String,
    archives: Vec<SourceFile>,
}

#[derive(Deserialize)]
struct SourceFile {
    file: String,
}

#[derive(Deserialize)]
struct Downloads {
    url: String,
}

/// What OBS Studio's release for `target_os` carries, as [`OBS_LIST`] lists it, each with its
/// texts and the archives of its source, which must be of the release `sources.json` lists. A
/// list that names nothing of `target_os`, a text that is not there, or a source archive the
/// downloads site does not mirror fails, so the page cannot leave out what ships.
fn obs_packages(
    places: &Places,
    target_os: &str,
    texts: &mut Texts,
    read: &mut Vec<PathBuf>,
) -> Result<Vec<Package>, String> {
    let path = places.repository.join(OBS_LIST);
    let list: ObsList = serde_json::from_value(read_json(&path, read)?)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let sources_path = places.desktop.join("sources.json");
    let groups: HashMap<String, SourceGroup> =
        serde_json::from_value(read_json(&sources_path, read)?)
            .map_err(|error| format!("{}: {error}", sources_path.display()))?;
    let downloads_path = places.desktop.join("downloads.json");
    let downloads: Downloads = serde_json::from_value(read_json(&downloads_path, read)?)
        .map_err(|error| format!("{}: {error}", downloads_path.display()))?;
    let group = groups
        .get("obs")
        .ok_or(format!("{} has no obs group", sources_path.display()))?;
    if group.version != list.version {
        return Err(format!(
            "{} lists the sources of OBS Studio {}, but {} lists OBS Studio {}",
            sources_path.display(),
            group.version,
            path.display(),
            list.version
        ));
    }
    let release = format!("OBS Studio {}", list.version);
    let mut packages = Vec::new();
    for library in list.libraries {
        if !library.systems.iter().any(|system| system == target_os) {
            continue;
        }
        let kept = library
            .texts
            .iter()
            .map(|file| {
                let text = places.native_texts.join(file);
                read.push(text.clone());
                let body = std::fs::read(&text)
                    .map_err(|error| format!("{}: {}: {error}", library.name, text.display()))?;
                Ok(LicenseFile {
                    file: file.clone(),
                    text: texts.add(&String::from_utf8_lossy(&body)),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        if kept.is_empty() {
            return Err(format!(
                "{}: {} names no text",
                path.display(),
                library.name
            ));
        }
        let sources = library
            .sources
            .iter()
            .map(|file| {
                if !group.archives.iter().any(|archive| archive.file == *file) {
                    return Err(format!(
                        "{} names {file} as {}'s source, which {} does not list",
                        path.display(),
                        library.name,
                        sources_path.display()
                    ));
                }
                Ok(SourceArchive {
                    file: file.clone(),
                    url: format!("{}/sources/{}", downloads.url, uri_component(file)),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        packages.push(Package {
            version: (!library.bundled).then(|| list.version.clone()),
            bundled_in: library.bundled.then(|| release.clone()),
            name: library.name,
            license: library.license,
            url: Some(library.url),
            texts: kept,
            standard_text: false,
            chromium: false,
            sources,
        });
    }
    if packages.is_empty() {
        return Err(format!(
            "{} lists nothing {target_os}'s release carries",
            path.display()
        ));
    }
    Ok(packages)
}

/// `text` as a URL's path segment, encoded as JavaScript's `encodeURIComponent` encodes it, as
/// the TypeScript client's attributions write the same addresses.
fn uri_component(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// zypak, with its licence as the Electron app's attributions keep it.
fn zypak(places: &Places, read: &mut Vec<PathBuf>) -> Found {
    let dir = places.native_texts.clone();
    read.push(dir.join("zypak-LICENSE"));
    Found {
        name: "zypak".to_owned(),
        version: Some(ZYPAK_VERSION.to_owned()),
        license: "BSD-3-Clause".to_owned(),
        url: Some("https://github.com/refi64/zypak".to_owned()),
        dir,
        // Each file there is named for its library first, so no other is taken for a licence
        // file of zypak's; only the one declared is read.
        depth: 0,
        declared: Some("zypak-LICENSE".to_owned()),
    }
}

/// The faces `aspen_gpui::fonts` falls back to, read where it reads them: Noto Sans and each
/// family `client/packages/app/fallbackFonts.json` names, each a Fontsource package, and Noto
/// Color Emoji as `client/scripts/noto_emoji.py` builds it.
fn fallback_fonts(places: &Places, read: &mut Vec<PathBuf>) -> Result<Vec<Found>, String> {
    let app = places.repository.join("client/packages/app");
    let families = read_json(&app.join("fallbackFonts.json"), read)?;
    let ids = |key: &str| -> Result<Vec<String>, String> {
        families
            .get(key)
            .and_then(serde_json::Value::as_array)
            .ok_or(format!("fallbackFonts.json names no {key}"))?
            .iter()
            .map(|id| {
                id.as_str()
                    .map(str::to_owned)
                    .ok_or(format!("fallbackFonts.json: {key} holds {id}"))
            })
            .collect()
    };
    let packages = std::iter::once("@fontsource-variable/noto-sans".to_owned())
        .chain(
            ids("variable")?
                .into_iter()
                .chain(ids("han")?)
                .map(|id| format!("@fontsource-variable/noto-sans-{id}")),
        )
        .chain(
            ids("static")?
                .into_iter()
                .map(|id| format!("@fontsource/noto-sans-{id}")),
        )
        .chain(
            ids("serifVariable")?
                .into_iter()
                .map(|id| format!("@fontsource-variable/noto-serif-{id}")),
        );
    let mut found = Vec::new();
    for package in packages {
        let dir = app.join("node_modules").join(&package);
        let manifest = read_json(&dir.join("package.json"), read)?;
        found.push(Found {
            name: string_at(&manifest, &["name"], &dir)?,
            version: Some(string_at(&manifest, &["version"], &dir)?),
            license: string_at(&manifest, &["license"], &dir)?,
            url: Some(string_at(&manifest, &["repository", "url"], &dir)?),
            dir,
            depth: 0,
            declared: None,
        });
    }
    let emoji = app.join("fonts/noto-color-emoji");
    let emoji_manifest = read_json(&emoji.join("manifest.json"), read)?;
    found.push(Found {
        name: "Noto Color Emoji".to_owned(),
        version: Some(
            string_at(&emoji_manifest, &["source", "commit"], &emoji)?
                .chars()
                .take(12)
                .collect(),
        ),
        license: "OFL-1.1".to_owned(),
        url: Some(format!(
            "https://github.com/{}",
            string_at(&emoji_manifest, &["source", "repository"], &emoji)?
        )),
        dir: emoji,
        depth: 0,
        declared: None,
    });
    read.extend(found.iter().map(|found| found.dir.clone()));
    Ok(found)
}

fn read_json(path: &Path, read: &mut Vec<PathBuf>) -> Result<serde_json::Value, String> {
    read.push(path.to_owned());
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
}

fn string_at(value: &serde_json::Value, path: &[&str], from: &Path) -> Result<String, String> {
    path.iter()
        .try_fold(value, |value, key| value.get(key))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or(format!("{} names no {}", from.display(), path.join(".")))
}

/// Each distinct text once, by index.
#[derive(Default)]
struct Texts {
    list: Vec<String>,
    index: HashMap<String, usize>,
}

impl Texts {
    fn add(&mut self, body: &str) -> usize {
        let text = normalized(body);
        if let Some(&index) = self.index.get(&text) {
            return index;
        }
        let index = self.list.len();
        self.list.push(text.clone());
        self.index.insert(text, index);
        index
    }
}

/// A text with its line endings as `\n`, no space at the ends of its lines, and no blank lines
/// before or after it, so texts that differ only there are kept once.
fn normalized(body: &str) -> String {
    let unified = body.replace("\r\n", "\n").replace('\r', "\n");
    let lines = unified
        .split('\n')
        .map(|line| line.trim_end_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n");
    lines.trim_start_matches('\n').trim_end().to_owned()
}

fn attribute(found: Found, places: &Places, texts: &mut Texts) -> Result<Package, String> {
    let label = format!(
        "{} {}",
        found.name,
        found.version.as_deref().unwrap_or_default()
    );
    let mut files = license_files(&found.dir, found.depth)
        .map_err(|error| format!("{label}: reading {}: {error}", found.dir.display()))?;
    if let Some(declared) = &found.declared {
        let declared = declared.replace('\\', "/");
        if !files.contains(&declared) {
            files.push(declared);
        }
    }
    let mut kept = files
        .into_iter()
        .map(|file| {
            let path = found.dir.join(&file);
            let bytes =
                std::fs::read(&path).map_err(|error| format!("{label}: {file}: {error}"))?;
            Ok(LicenseFile {
                text: texts.add(&String::from_utf8_lossy(&bytes)),
                file,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let standard_text = kept.is_empty();
    if standard_text {
        let ids = license_ids(&found.license);
        if ids.is_empty() {
            return Err(format!("{label}: no licence file, and no licence named"));
        }
        for id in ids {
            let path = places.spdx.join(format!("{id}.txt"));
            let text = std::fs::read_to_string(&path).map_err(|_| {
                format!(
                    "{label}: no licence file, and no standard text for {id} in {}",
                    places.spdx.display()
                )
            })?;
            kept.push(LicenseFile {
                file: id,
                text: texts.add(&text),
            });
        }
    }
    Ok(Package {
        name: found.name,
        version: found.version,
        license: found.license,
        url: found.url,
        texts: kept,
        standard_text,
        chromium: false,
        bundled_in: None,
        sources: Vec::new(),
    })
}

/// The licences and exceptions an SPDX expression names (`MIT OR Apache-2.0`, `MIT/Apache-2.0`),
/// each once, in the order named.
fn license_ids(expression: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for word in expression
        .split(['(', ')', '/'])
        .flat_map(str::split_whitespace)
    {
        if matches!(word.to_uppercase().as_str(), "OR" | "AND" | "WITH") {
            continue;
        }
        if !ids.iter().any(|id| id == word) {
            ids.push(word.to_owned());
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expression_names_each_licence_once() {
        assert_eq!(license_ids("MIT OR Apache-2.0"), ["MIT", "Apache-2.0"]);
        assert_eq!(license_ids("MIT/Apache-2.0"), ["MIT", "Apache-2.0"]);
        assert_eq!(
            license_ids("(MIT OR Apache-2.0) AND Unicode-3.0"),
            ["MIT", "Apache-2.0", "Unicode-3.0"]
        );
        assert_eq!(
            license_ids("Apache-2.0 WITH LLVM-exception OR MIT"),
            ["Apache-2.0", "LLVM-exception", "MIT"]
        );
        assert!(license_ids("").is_empty());
    }

    #[test]
    fn texts_differing_only_in_spacing_are_kept_once() {
        let mut texts = Texts::default();
        let first = texts.add("\n\nMIT License\r\n\r\nCopyright  \n");
        let second = texts.add("MIT License\n\nCopyright\n\n\n");
        assert_eq!(first, second);
        assert_eq!(texts.list, ["MIT License\n\nCopyright"]);
        assert_ne!(texts.add("Apache License"), first);
    }

    #[test]
    fn webrtc_is_listed_with_every_library_built_into_it() {
        let path = std::env::temp_dir().join(format!("aspen-notices-{}.json", std::process::id()));
        let list = |libraries: &str| {
            std::fs::write(
                &path,
                format!(r#"{{"milestone": "M157", "libraries": [{libraries}]}}"#),
            )
            .expect("the temporary directory is writable");
            let mut texts = Texts::default();
            webrtc_packages(&path, &mut texts, &mut Vec::new()).map(|found| (found, texts.list))
        };
        let webrtc = r#"{"name": "webrtc", "text": "The WebRTC project authors\n"}"#;
        let opus = r#"{"name": "opus", "text": "Xiph.Org Foundation"}"#;
        let (found, texts) = list(&format!("{opus}, {webrtc}")).expect("the notices read");
        let listed = found
            .iter()
            .map(|package| {
                (
                    package.name.as_str(),
                    package.version.as_deref(),
                    texts[package.texts[0].text].as_str(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            listed,
            [
                ("opus", None, "Xiph.Org Foundation"),
                ("webrtc", Some("M157"), "The WebRTC project authors"),
            ]
        );
        assert!(list(opus).is_err(), "a list without WebRTC is damaged");
        assert!(list(&format!(r#"{webrtc}, {{"name": "opus", "text": ""}}"#)).is_err());
        std::fs::remove_file(&path).expect("the file was just written");
    }

    #[test]
    fn a_path_segment_is_encoded_as_javascript_encodes_it() {
        assert_eq!(uri_component("srt-1.5.2.zip"), "srt-1.5.2.zip");
        assert_eq!(
            uri_component("libunity_7.1.4+19.04.orig.tar.gz"),
            "libunity_7.1.4%2B19.04.orig.tar.gz"
        );
        assert_eq!(uri_component("a b/é"), "a%20b%2F%C3%A9");
    }

    #[test]
    fn each_release_of_obs_studio_is_listed_with_its_texts_and_sources() {
        let places = Places::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join(".."));
        for os in ["macos", "windows"] {
            let mut texts = Texts::default();
            let listed = obs_packages(&places, os, &mut texts, &mut Vec::new())
                .unwrap_or_else(|error| panic!("{os}: {error}"));
            let obs = listed
                .iter()
                .find(|package| package.name.starts_with("OBS Studio"))
                .expect("libobs itself");
            assert!(obs.version.is_some() && obs.bundled_in.is_none());
            assert!(!obs.sources.is_empty(), "GPL obliges its source");
            for package in &listed {
                assert!(!package.texts.is_empty(), "{} has its texts", package.name);
                assert_eq!(
                    package.version.is_none(),
                    package.bundled_in.is_some(),
                    "{} has a version or a release",
                    package.name
                );
            }
        }
        let mac = |name: &str| {
            obs_packages(&places, "macos", &mut Texts::default(), &mut Vec::new())
                .expect("the list reads")
                .iter()
                .any(|package| package.name == name)
        };
        // The macOS release's FFmpeg links x264; Detours is the Windows hook's.
        assert!(mac("x264") && mac("FFmpeg"));
        assert!(!mac("Microsoft Detours"));
        assert!(
            obs_packages(&places, "linux", &mut Texts::default(), &mut Vec::new()).is_err(),
            "no Linux build carries OBS's release"
        );
    }

    #[test]
    fn the_newest_of_several_versions_is_kept() {
        assert!(version_key("0.10.0") > version_key("0.9.1"));
        assert!(version_key("1.0.0") > version_key("0.99.0"));
    }
}
