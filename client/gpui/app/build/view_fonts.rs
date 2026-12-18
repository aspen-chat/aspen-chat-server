//! Writes `view-fonts.css`, every face the web build serves as a stylesheet, by which plugins'
//! views draw in the app's fonts. The TypeScript client's build names the same faces by the same
//! families (`client/packages/app/viewFonts.ts`), since a view is handed the stylesheet's address
//! and the stacks naming its families whichever client its deployment serves.

use crate::fontsource::{self, EVERY_CODE_POINT, Slice};
use crate::shipped::{EMOJI_FAMILY, EMOJI_UNSCALED_FAMILY, EmojiManifest, Face, REGISTERED};
use cssparser::{
    AtRuleParser, CowRcStr, ParseError, Parser, ParserInput, ParserState, QualifiedRuleParser,
    StyleSheetParser,
};
use std::fmt::Write as _;
use std::path::Path;

/// The rules of the faces `app/src/faces.css` imports from Fontsource, Aspen's own among them, and
/// of the `fallbacks` it does not. `serve` answers a file's address, from the page's root.
pub fn css(
    app: &Path,
    emoji: &Path,
    fallbacks: &[Face],
    mut serve: impl FnMut(&Path) -> Result<String, String>,
) -> Result<String, String> {
    let mut rules: Vec<String> = Vec::new();
    for stylesheet in imports(&app.join("src/faces.css"))? {
        let path = app.join("node_modules").join(&stylesheet);
        let directory = path.parent().unwrap_or(app);
        println!("cargo::rerun-if-changed={}", path.display());
        for slice in fontsource::slices(&read(&path)?)
            .map_err(|error| format!("{}: {error}", path.display()))?
        {
            rules.push(rule(&slice, &serve(&directory.join(&slice.url))?));
        }
    }
    let manifest = EmojiManifest::read(emoji)?;
    for face in fallbacks {
        let rule = match face.family.as_str() {
            EMOJI_FAMILY | EMOJI_UNSCALED_FAMILY => emoji_rule(
                face,
                &manifest,
                &serve(&face.file)?,
                &serve(&emoji.join(&manifest.sbix))?,
            ),
            family => rule(
                &Slice {
                    family: family.strip_prefix(REGISTERED).unwrap_or(family).into(),
                    italic: face.italic,
                    weights: face.weights,
                    url: String::new(),
                    ranges: face.ranges.clone(),
                },
                &serve(&face.file)?,
            ),
        };
        // Noto Sans, which `faces.css` imports too.
        if !rules.contains(&rule) {
            rules.push(rule);
        }
    }
    Ok(rules.concat())
}

fn rule(slice: &Slice, address: &str) -> String {
    let Slice {
        family,
        italic,
        weights: [lightest, heaviest],
        url: _,
        ranges,
    } = slice;
    let style = if *italic { "italic" } else { "normal" };
    let mut css = format!(
        "@font-face {{\n  font-family: \"{family}\";\n  font-style: {style};\n  \
         font-display: swap;\n  font-weight: {lightest} {heaviest};\n  \
         src: url(\"{address}\") format(\"woff2\");\n"
    );
    if *ranges != [EVERY_CODE_POINT] {
        let ranges: Vec<String> = ranges
            .iter()
            .map(|range| format!("U+{:X}-{:X}", range.start(), range.end()))
            .collect();
        writeln!(css, "  unicode-range: {};", ranges.join(",")).expect("a String takes it");
    }
    css.push_str("}\n");
    css
}

/// An emoji face, in COLRv1 and as pictures, of which a browser fetches the one it draws, with no
/// `unicode-range`: WebKit draws a sequence apart when its characters come from different slices.
///
/// `size-adjust` scales the face's metrics with its glyphs, so they are divided by it: a line
/// holding an emoji is as tall as it is at the face's own size.
fn emoji_rule(face: &Face, manifest: &EmojiManifest, colrv1: &str, sbix: &str) -> String {
    let scale = face.size_adjust;
    let metrics = if scale == 1. {
        String::new()
    } else {
        let percent = |number: f32| format!("{:.4}%", number * 100.);
        format!(
            "  size-adjust: {};\n  ascent-override: {};\n  descent-override: {};\n  \
             line-gap-override: {};\n",
            percent(scale),
            percent(manifest.metrics.ascent / scale),
            percent(manifest.metrics.descent / scale),
            percent(manifest.metrics.line_gap / scale),
        )
    };
    format!(
        "@font-face {{\n  font-family: \"{}\";\n  font-style: normal;\n  font-display: swap;\n  \
         font-weight: {};\n{metrics}  src:\n    \
         url(\"{colrv1}\") format(\"woff2\") tech(color-COLRv1),\n    \
         url(\"{sbix}\") format(\"woff2\") tech(color-sbix);\n}}\n",
        face.family, face.weights[0],
    )
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

/// What the stylesheet at `path` imports, which is all it may hold.
fn imports(path: &Path) -> Result<Vec<String>, String> {
    println!("cargo::rerun-if-changed={}", path.display());
    let css = read(path)?;
    let mut input = ParserInput::new(&css);
    let mut parser = Parser::new(&mut input);
    StyleSheetParser::new(&mut parser, &mut Imports)
        .map(|rule| {
            rule.map_err(|(error, rule)| format!("{}: {rule:?}: {:?}", path.display(), error.kind))
        })
        .collect()
}

struct Imports;

impl<'i> AtRuleParser<'i> for Imports {
    type Prelude = String;
    type AtRule = String;
    type Error = String;

    fn parse_prelude<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
    ) -> Result<String, ParseError<'i, String>> {
        if name.eq_ignore_ascii_case("import") {
            Ok(input.expect_url_or_string()?.to_string())
        } else {
            Err(input.new_custom_error(format!("@{name} is not @import")))
        }
    }

    fn rule_without_block(&mut self, import: String, _: &ParserState) -> Result<String, ()> {
        Ok(import)
    }
}

impl<'i> QualifiedRuleParser<'i> for Imports {
    type Prelude = ();
    type QualifiedRule = String;
    type Error = String;
}
