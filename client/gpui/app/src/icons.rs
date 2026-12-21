//! The icons the app draws: Phosphor's (MIT, `client/gpui/icons/LICENSE`), the set and release the
//! TypeScript client draws, with the few only this one draws (`OWN` in `icons.py`), and the one that
//! client draws itself from Phosphor's geometry. Their
//! SVGs are built into every build (`client/gpui/icons/`, fetched by `icons.py`; `build/icons.rs`
//! makes `Icon` from its manifest), since the web build has no files to read.
//!
//! `Icon` names an icon in Phosphor's regular weight and `Icon::weight` in another; both are
//! `IconNamed`, so gpui-kit's `Icon::new`, `Button::icon`, and `PopupMenuItem::icon` take either.
//! They draw only where the application was given `Assets`.

use aspen_client_core::i18n::{self, Direction};
use gpui_kit::assets::IconNamed;
use gpui_kit::component::Icon as Glyph;
use gpui_kit::{AssetSource, Result, SharedString, Styled as _, Transformation, px, size};
use std::borrow::Cow;

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

impl Icon {
    pub const fn weight(self, weight: Weight) -> Weighted {
        Weighted { icon: self, weight }
    }

    /// This icon `side` pixels across, whatever the text's size and the button it is in, as
    /// `size={side}` draws it in the TypeScript client.
    pub fn sized(self, side: f32) -> Glyph {
        self.weight(Weight::Regular).sized(side)
    }

    /// This icon pointing along the text: mirrored while the language shown runs right to left,
    /// where the TypeScript client gives its element `rtl:-scale-x-100`. That client mirrors by
    /// where an icon is drawn, not by which icon it is (a sign-out door is mirrored in a menu and
    /// not in a group DM's header), so each place that points along the text asks for it; only
    /// an icon `mirrored_in_rtl`, one that client mirrors somewhere, may.
    pub fn along_text(self) -> Glyph {
        debug_assert!(
            self.mirrored_in_rtl(),
            "the TypeScript client never mirrors {self:?}"
        );
        let glyph = Glyph::new(self);
        match i18n::shown().direction {
            Direction::LeftToRight => glyph,
            Direction::RightToLeft => glyph.transform(Transformation::scale(size(-1., 1.))),
        }
    }
}

/// An icon in a weight other than regular, as `weight="bold"` names one in the TypeScript client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Weighted {
    pub icon: Icon,
    pub weight: Weight,
}

impl Weighted {
    fn asset_path(self) -> &'static str {
        PATHS[self.icon as usize][self.weight as usize]
    }

    /// See [`Icon::sized`].
    pub fn sized(self, side: f32) -> Glyph {
        Glyph::new(self).size(px(side))
    }
}

impl IconNamed for Icon {
    fn path(self) -> SharedString {
        self.weight(Weight::Regular).path()
    }
}

impl IconNamed for Weighted {
    fn path(self) -> SharedString {
        self.asset_path().into()
    }
}

// The icons gpui-kit's own controls draw (a menu's tick, a dialog's close button), all those its
// `Assets` has, built in as Aspen's are. Its own source for the web asks the server for each
// instead, again in every frame while one is missing.
gpui_kit::assets::icon_assets!(
    KitIcons,
    [
        ALargeSmall,
        ArrowDown,
        ArrowLeft,
        ArrowRight,
        ArrowUp,
        Asterisk,
        Ban,
        BatteryCharging,
        BatteryFull,
        BatteryLow,
        BatteryMedium,
        BatteryWarning,
        Battery,
        Bell,
        BookOpen,
        Bot,
        Building2,
        Calendar,
        CaseSensitive,
        ChartPie,
        Check,
        ChevronDown,
        ChevronLeft,
        ChevronRight,
        ChevronUp,
        ChevronsUpDown,
        CircleAlert,
        CircleCheck,
        CircleUser,
        CircleX,
        Close,
        Copy,
        Cpu,
        Dash,
        Delete,
        EllipsisVertical,
        Ellipsis,
        ExternalLink,
        EyeOff,
        Eye,
        FileText,
        File,
        FolderClosed,
        FolderOpen,
        Folder,
        Frame,
        GalleryVerticalEnd,
        Github,
        Globe,
        HardDrive,
        HeartOff,
        Heart,
        Inbox,
        Info,
        Inspector,
        LayoutDashboard,
        LoaderCircle,
        Loader,
        Map,
        Maximize,
        MemoryStick,
        Menu,
        Mic,
        Minimize,
        Minus,
        Moon,
        Network,
        Palette,
        PanelBottomOpen,
        PanelBottom,
        PanelLeftClose,
        PanelLeftOpen,
        PanelLeft,
        PanelRightClose,
        PanelRightOpen,
        PanelRight,
        Pause,
        Play,
        Plus,
        Redo2,
        Redo,
        RefreshCw,
        Replace,
        ResizeCorner,
        RotateCw,
        Search,
        Settings2,
        Settings,
        SortAscending,
        SortDescending,
        SquareTerminal,
        Square,
        StarFill,
        StarOff,
        Star,
        Sun,
        ThumbsDown,
        ThumbsUp,
        TriangleAlert,
        Undo2,
        Undo,
        User,
        WholeWord,
        WindowClose,
        WindowMaximize,
        WindowMinimize,
        WindowRestore
    ]
);

/// The application's assets: the icons here, and gpui-kit's own, for every other path.
#[derive(Default)]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match svg(path) {
            Some(svg) => Ok(Some(Cow::Borrowed(svg))),
            None => KitIcons.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths: Vec<SharedString> = PATHS
            .iter()
            .flatten()
            .filter(|asset| asset.starts_with(path))
            .map(|asset| SharedString::from(*asset))
            .collect();
        paths.extend(KitIcons.list(path)?);
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_gpui_kits_controls_draw_is_built_in() {
        let drawn = |assets: &dyn AssetSource| -> BTreeSet<SharedString> {
            assets.list("icons/").unwrap().into_iter().collect()
        };
        assert_eq!(drawn(&KitIcons), drawn(&gpui_kit::assets::Assets::new("")));
    }

    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    const PACKAGE: &str = "@phosphor-icons/react";

    fn app() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/app")
    }

    /// Every TypeScript file of the TypeScript client's app, with its text.
    fn typescript() -> Vec<(PathBuf, String)> {
        let mut files = Vec::new();
        let mut directories = vec![app().join("src")];
        while let Some(directory) = directories.pop() {
            for entry in std::fs::read_dir(&directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    directories.push(path);
                } else if path
                    .extension()
                    .is_some_and(|extension| extension == "ts" || extension == "tsx")
                {
                    let text = std::fs::read_to_string(&path).unwrap();
                    files.push((path, text));
                }
            }
        }
        assert!(!files.is_empty(), "no TypeScript under {}", app().display());
        files
    }

    /// The icons an `import { … } from "@phosphor-icons/react"` names, by their names less `Icon`.
    /// Any other form of import from the package fails, since what it names would be missed.
    fn imported(path: &Path, text: &str, icons: &mut BTreeSet<String>) {
        let quoted = format!("\"{PACKAGE}\"");
        for (at, _) in text.match_indices(&quoted) {
            let unknown = || -> ! {
                panic!(
                    "{} imports {PACKAGE} in a form not read here",
                    path.display()
                )
            };
            let before = text[..at].trim_end();
            let Some(before) = before.strip_suffix("from") else {
                unknown()
            };
            let Some(before) = before.trim_end().strip_suffix('}') else {
                unknown()
            };
            let Some(open) = before.rfind('{') else {
                unknown()
            };
            let head = before[..open].trim_end();
            if !(head.ends_with("import") || head.ends_with("import type")) {
                unknown();
            }
            for specifier in before[open + 1..].split(',') {
                let specifier = specifier.trim();
                if specifier.is_empty() || specifier.starts_with("type ") {
                    continue;
                }
                let name = specifier.split(" as ").next().unwrap().trim();
                // The rest of what the package exports (`IconBase`) is not an icon.
                if let Some(icon) = name.strip_suffix("Icon") {
                    icons.insert(icon.to_owned());
                }
            }
        }
    }

    fn names(icons: impl Iterator<Item = Icon>) -> BTreeSet<String> {
        icons.map(|icon| format!("{icon:?}")).collect()
    }

    /// Fails naming only the icons the two sets differ by.
    fn same(what: &str, here: BTreeSet<String>, typescript: BTreeSet<String>) {
        let missing: Vec<_> = typescript.difference(&here).collect();
        let extra: Vec<_> = here.difference(&typescript).collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "{what} differ from the TypeScript client's: it has {missing:?} and not {extra:?}. \
             Run client/gpui/icons/icons.py fetch."
        );
    }

    /// An icon the TypeScript client starts to import, or to draw itself, fails here until
    /// `icons.py fetch` has fetched it, and one it stops using fails until it is dropped.
    #[test]
    fn the_icons_are_the_ones_the_typescript_client_draws() {
        let mut phosphor = BTreeSet::new();
        for (path, text) in typescript() {
            imported(&path, &text, &mut phosphor);
        }
        let drawn: BTreeSet<String> = std::fs::read_dir(app().join("src/icons"))
            .unwrap()
            .filter_map(|entry| {
                let name = entry.unwrap().file_name().into_string().unwrap();
                name.strip_suffix("Icon.tsx").map(str::to_owned)
            })
            .collect();
        same(
            "Phosphor's icons",
            names(
                Icon::ALL
                    .into_iter()
                    .filter(|icon| !icon.drawn() && !Icon::OWN.contains(icon)),
            ),
            phosphor,
        );
        same(
            "its own icons",
            names(Icon::ALL.into_iter().filter(|icon| icon.drawn())),
            drawn,
        );
    }

    /// The icons whose element the TypeScript client gives `rtl:-scale-x-100`: the last element
    /// opened before the class is the one it is on. An element that is neither an icon here nor
    /// the app's own inline `svg` fails, since it may be an icon this test cannot see.
    #[test]
    fn the_icons_mirrored_in_rtl_are_the_ones_the_typescript_client_mirrors() {
        let known = names(Icon::ALL.into_iter());
        let mut mirrored = BTreeSet::new();
        for (path, text) in typescript() {
            for (at, _) in text.match_indices("rtl:-scale-x-100") {
                let opened = text[..at]
                    .match_indices('<')
                    .map(|(open, _)| &text[open + 1..at])
                    .rfind(|tag| tag.starts_with(|first: char| first.is_ascii_alphabetic()))
                    .unwrap_or_default();
                let tag: String = opened
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '.')
                    .collect();
                if tag == "svg" {
                    continue;
                }
                match tag.strip_suffix("Icon") {
                    Some(icon) if known.contains(icon) => {
                        mirrored.insert(icon.to_owned());
                    }
                    _ => panic!("{} mirrors <{tag}>, none of the icons", path.display()),
                }
            }
        }
        same(
            "the icons mirrored in right-to-left text",
            names(Icon::ALL.into_iter().filter(|icon| icon.mirrored_in_rtl())),
            mirrored,
        );
    }

    /// A bumped `@phosphor-icons/react` fails here until `icons.py fetch` has fetched the core
    /// commit its release was built from.
    #[test]
    fn the_icons_are_the_release_the_typescript_client_bundles() {
        let package = app()
            .join("node_modules")
            .join(PACKAGE)
            .join("package.json");
        let text = std::fs::read_to_string(&package).unwrap_or_else(|error| {
            panic!(
                "{}: {error}. Run `pnpm install` in client/.",
                package.display()
            )
        });
        let package: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            package["version"].as_str(),
            Some(PHOSPHOR_VERSION),
            "run client/gpui/icons/icons.py fetch"
        );
    }

    #[test]
    fn every_icon_loads_in_every_weight() {
        let assets = Assets;
        for icon in Icon::ALL {
            for weight in Weight::ALL {
                let path = icon.weight(weight).path();
                let svg = assets.load(&path).unwrap().unwrap();
                assert!(svg.starts_with(b"<svg "), "{path}");
            }
            assert_eq!(icon.path(), icon.weight(Weight::Regular).path());
        }
    }

    #[test]
    fn gpui_kits_icons_load_through_the_same_assets() {
        let path = gpui_kit::component::IconName::Check.path();
        assert!(Assets.load(&path).unwrap().is_some(), "{path}");
    }
}
