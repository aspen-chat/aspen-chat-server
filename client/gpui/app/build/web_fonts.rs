//! Lists the faces text falls back to into the web build (`src/fonts/web.rs`), each file under a
//! name saying what it holds (`served.rs`).

use crate::fontsource::EVERY_CODE_POINT;
use crate::served::Served;
use crate::shipped::{self, EMOJI_FAMILY, EMOJI_UNSCALED_FAMILY, Shipped};
use crate::view_fonts;
use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

/// Where the files are served.
const DIRECTORY: &str = "fonts/";

/// Writes `web_fonts.postcard`, a [`Shipped`] whose files are the names they are served under in
/// `/assets/fonts/`, to `out`, with the stylesheet of the same files plugins' views take
/// (`view_fonts`), served as `stylesheet`, and the files served. `app` is the TypeScript client's
/// package.
pub fn write(app: &Path, stylesheet: &str, out: &Path) -> Result<(), String> {
    println!("cargo::rerun-if-changed=build/web_fonts.rs");
    println!("cargo::rerun-if-changed=build/view_fonts.rs");
    println!("cargo::rerun-if-changed=build/served.rs");
    println!("cargo::rerun-if-changed=src/fonts/shipped.rs");
    println!("cargo::rerun-if-changed=src/fonts/fontsource.rs");
    let chosen = app.join("fallbackFonts.json");
    println!("cargo::rerun-if-changed={}", chosen.display());
    let emoji = app.join("fonts/noto-color-emoji");
    println!(
        "cargo::rerun-if-changed={}",
        emoji.join("manifest.json").display()
    );
    let Shipped {
        families,
        mut faces,
    } = shipped::read(&app.join("node_modules"), &emoji)
        .map_err(|error| format!("{error}; run `pnpm install` in client/"))?;
    let mut served = Served::default();
    let mut names: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut serve = |file: &Path| match names.get(file) {
        Some(name) => Ok::<_, String>(name.clone()),
        None => {
            let name = served.add(DIRECTORY, file)?;
            names.insert(file.to_owned(), name.clone());
            println!("cargo::rerun-if-changed={}", file.display());
            Ok(name)
        }
    };
    let css = view_fonts::css(app, &emoji, &faces, |file| {
        Ok(format!("assets/{DIRECTORY}{}", serve(file)?))
    })?;
    for face in &mut faces {
        if face.family == EMOJI_FAMILY || face.family == EMOJI_UNSCALED_FAMILY {
            // Cut to what it has, or every character Aspen's own faces lack would fetch it, the
            // largest file by far, to find that it lacks it too.
            assert_eq!(face.ranges, [EVERY_CODE_POINT]);
            face.ranges = mapped(&face.file)?;
        }
        face.file = serve(&face.file)?.into();
    }
    let written = out.join("view-fonts.css");
    std::fs::write(&written, css).map_err(|error| error.to_string())?;
    served.add_to_root(stylesheet, &written);
    let listing = postcard::to_stdvec(&Shipped { families, faces })
        .map_err(|error| format!("writing the listing: {error}"))?;
    std::fs::write(out.join("web_fonts.postcard"), listing).map_err(|error| error.to_string())?;
    served.write(out)
}

/// The characters `file`'s `cmap` maps, as ranges.
fn mapped(file: &Path) -> Result<Vec<RangeInclusive<u32>>, String> {
    let said = |error: String| format!("{}: {error}", file.display());
    let woff2 = std::fs::read(file).map_err(|error| said(error.to_string()))?;
    let face = wuff::decompress_woff2(&woff2).map_err(|error| said(format!("{error:?}")))?;
    let face = ttf_parser::Face::parse(&face, 0).map_err(|error| said(error.to_string()))?;
    let mut characters = std::collections::BTreeSet::new();
    for subtable in face
        .tables()
        .cmap
        .ok_or_else(|| said("it maps no characters".into()))?
        .subtables
        .into_iter()
        .filter(|subtable| subtable.is_unicode())
    {
        subtable.codepoints(|code| {
            if subtable.glyph_index(code).is_some_and(|glyph| glyph.0 != 0) {
                characters.insert(code);
            }
        });
    }
    let mut ranges: Vec<RangeInclusive<u32>> = Vec::new();
    for code in characters {
        match ranges.last_mut() {
            Some(last) if *last.end() + 1 == code => *last = *last.start()..=code,
            _ => ranges.push(code..=code),
        }
    }
    Ok(ranges)
}
