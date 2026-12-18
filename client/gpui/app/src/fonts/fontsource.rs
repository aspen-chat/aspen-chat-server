//! Reads a Fontsource stylesheet's `@font-face` rules, as `fallbackFonts.ts` reads them for the
//! TypeScript client's stylesheets: each slice's family, slant, weights, file, and Unicode ranges.

use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, ParseError, Parser, ParserInput, ParserState,
    QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, StyleSheetParser, UnicodeRange,
};
use std::ops::RangeInclusive;

/// Every code point: the `unicode-range` of an `@font-face` that names none.
pub const EVERY_CODE_POINT: RangeInclusive<u32> = 0..=0x10FFFF;

/// One `@font-face` rule: a face of a family, cut to the characters of its ranges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slice {
    pub family: String,
    pub italic: bool,
    /// The lightest and heaviest weight it draws, which a static face draws alike.
    pub weights: [u16; 2],
    /// Its first `src` URL, relative to the stylesheet.
    pub url: String,
    /// The code points it is used for: its `unicode-range`, or every one where it has none.
    pub ranges: Vec<RangeInclusive<u32>>,
}

/// The `@font-face` rules of `css`, in order. Anything else a Fontsource stylesheet does not hold,
/// and a rule without a family or a source, is an error, since misreading one would draw text in
/// the wrong face.
pub fn slices(css: &str) -> Result<Vec<Slice>, String> {
    let mut input = ParserInput::new(css);
    let mut parser = Parser::new(&mut input);
    let mut rules = Rules;
    StyleSheetParser::new(&mut parser, &mut rules)
        .map(|rule| rule.map_err(|(error, rule)| format!("{rule:?}: {:?}", error.kind)))
        .collect()
}

struct Rules;

impl<'i> AtRuleParser<'i> for Rules {
    type Prelude = ();
    type AtRule = Slice;
    type Error = String;

    fn parse_prelude<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
    ) -> Result<(), ParseError<'i, String>> {
        if name.eq_ignore_ascii_case("font-face") {
            Ok(())
        } else {
            Err(input.new_custom_error(format!("@{name} is not @font-face")))
        }
    }

    fn parse_block<'t>(
        &mut self,
        _: (),
        _: &ParserState,
        input: &mut Parser<'i, 't>,
    ) -> Result<Slice, ParseError<'i, String>> {
        let mut descriptors = Descriptors;
        let (mut family, mut italic, mut url, mut ranges) = (None, false, None, None);
        let mut weights = [400, 400];
        for descriptor in RuleBodyParser::new(input, &mut descriptors) {
            match descriptor.map_err(|(error, _)| error)? {
                Descriptor::Family(name) => family = Some(name),
                Descriptor::Italic(slant) => italic = slant,
                Descriptor::Weights(read) => weights = read,
                Descriptor::Url(src) => url = Some(src),
                Descriptor::Ranges(read) => ranges = Some(read),
                Descriptor::Other => {}
            }
        }
        match (family, url) {
            (Some(family), Some(url)) => Ok(Slice {
                family,
                italic,
                weights,
                url,
                ranges: ranges.unwrap_or_else(|| vec![EVERY_CODE_POINT]),
            }),
            _ => {
                Err(input
                    .new_custom_error(String::from("an @font-face without a family or a source")))
            }
        }
    }
}

impl<'i> QualifiedRuleParser<'i> for Rules {
    type Prelude = ();
    type QualifiedRule = Slice;
    type Error = String;
}

enum Descriptor {
    Family(String),
    Italic(bool),
    Weights([u16; 2]),
    Url(String),
    Ranges(Vec<RangeInclusive<u32>>),
    Other,
}

struct Descriptors;

fn weight<'i>(input: &mut Parser<'i, '_>) -> Result<u16, ParseError<'i, String>> {
    let weight = input.expect_integer()?;
    u16::try_from(weight).map_err(|_| input.new_custom_error(format!("a weight of {weight}")))
}

impl<'i> DeclarationParser<'i> for Descriptors {
    type Declaration = Descriptor;
    type Error = String;

    fn parse_value<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
        _: &ParserState,
    ) -> Result<Descriptor, ParseError<'i, String>> {
        let descriptor = match &*name.to_ascii_lowercase() {
            "font-family" => Descriptor::Family(input.expect_string()?.to_string()),
            "font-style" => {
                let style = input.expect_ident()?.to_ascii_lowercase();
                Descriptor::Italic(style == "italic" || style == "oblique")
            }
            "font-weight" => {
                let lightest = weight(input)?;
                let heaviest = if input.is_exhausted() {
                    lightest
                } else {
                    weight(input)?
                };
                Descriptor::Weights([lightest, heaviest])
            }
            // The first source; a Fontsource rule names one, in WOFF2.
            "src" => Descriptor::Url(input.expect_url()?.to_string()),
            "unicode-range" => Descriptor::Ranges(input.parse_comma_separated(|input| {
                UnicodeRange::parse(input)
                    .map(|range| range.start..=range.end)
                    .map_err(Into::into)
            })?),
            _ => Descriptor::Other,
        };
        // What follows is read past: the source's `format()`.
        while input.next().is_ok() {}
        Ok(descriptor)
    }
}

impl<'i> AtRuleParser<'i> for Descriptors {
    type Prelude = ();
    type AtRule = Descriptor;
    type Error = String;
}

impl<'i> QualifiedRuleParser<'i> for Descriptors {
    type Prelude = ();
    type QualifiedRule = Descriptor;
    type Error = String;
}

impl<'i> RuleBodyItemParser<'i, Descriptor, String> for Descriptors {
    fn parse_declarations(&self) -> bool {
        true
    }

    fn parse_qualified(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fontsource_rule_reads_whole() {
        let css = "/* noto-sans-arabic-arabic-wght-normal */
@font-face {
  font-family: 'Noto Sans Arabic Variable';
  font-style: normal;
  font-display: swap;
  font-weight: 100 900;
  src: url(./files/noto-sans-arabic-arabic-wght-normal.woff2) format('woff2-variations');
  unicode-range: U+0600-06FF,U+200C-200E,U+FB50-FDFF,U+1EE00-1EE03;
}
@font-face {
  font-family: 'Noto Sans Variable';
  font-style: italic;
  font-weight: 400;
  src: url(./files/noto-sans-latin-wght-italic.woff2) format('woff2-variations');
  unicode-range: U+00??, U+2122;
}
@font-face {
  font-family: 'Whole';
  src: url(./files/whole.woff2) format('woff2');
}";
        assert_eq!(
            slices(css).unwrap(),
            [
                Slice {
                    family: "Noto Sans Arabic Variable".into(),
                    italic: false,
                    weights: [100, 900],
                    url: "./files/noto-sans-arabic-arabic-wght-normal.woff2".into(),
                    ranges: vec![
                        0x600..=0x6FF,
                        0x200C..=0x200E,
                        0xFB50..=0xFDFF,
                        0x1EE00..=0x1EE03
                    ],
                },
                Slice {
                    family: "Noto Sans Variable".into(),
                    italic: true,
                    weights: [400, 400],
                    url: "./files/noto-sans-latin-wght-italic.woff2".into(),
                    ranges: vec![0..=0xFF, 0x2122..=0x2122],
                },
                Slice {
                    family: "Whole".into(),
                    italic: false,
                    weights: [400, 400],
                    url: "./files/whole.woff2".into(),
                    ranges: vec![EVERY_CODE_POINT],
                },
            ]
        );
    }

    #[test]
    fn what_is_not_a_font_face_is_refused() {
        assert!(slices("body { color: red }").is_err());
        assert!(slices("@media print { }").is_err());
        assert!(slices("@font-face { font-family: 'No source'; }").is_err());
        assert!(
            slices("@font-face { font-family: 'W'; font-weight: 100 bold; src: url(a.woff2); }")
                .is_err()
        );
        assert!(slices("@font-face { src: url(a.woff2); unicode-range: nonsense; }").is_err());
    }
}
