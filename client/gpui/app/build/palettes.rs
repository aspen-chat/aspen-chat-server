//! Reads the palettes out of the TypeScript client's `styles.css` and writes them as Rust, so the
//! two clients draw from one list of palettes and one set of colour tokens.
//!
//! What it reads, and the only forms it accepts in them (anything else fails the build, since a
//! form it skipped would leave a colour the GPUI client draws differently):
//!
//! - every `:root[data-theme="<name>"]` rule's `--palette-*` values, one palette each; the rule
//!   whose selectors also include a bare `:root` is the default;
//! - the `:root[data-contrast="more"]` rule's `--palette-*` values, laid over each palette at more
//!   contrast;
//! - the `@theme` block's `--color-*` tokens, which are what the views draw with.
//!
//! A value is a hex colour, `light-dark(a, b)`, `var(--name)`, or `color-mix(in oklab, a p%, b)`.
//! Each token is resolved for every palette, both schemes, and both contrasts here, so the client
//! carries finished colours and does no colour arithmetic at run time.

use std::collections::HashMap;
use std::fmt::Write as _;

use cssparser::{Delimiter, ParseError, Parser, ParserInput, Token};

type Fail<'i> = ParseError<'i, String>;

#[derive(Clone, Debug)]
pub enum Expr {
    /// sRGB, each channel in 0..=1.
    Rgb([f64; 3]),
    LightDark(Box<Expr>, Box<Expr>),
    Var(String),
    /// `color-mix(in oklab, first share, second)`: `share` of the first, the rest of the second.
    Mix {
        first: Box<Expr>,
        share: f64,
        second: Box<Expr>,
    },
}

pub struct Palette {
    pub name: String,
    pub values: Vec<(String, Expr)>,
}

#[derive(Default)]
pub struct Sheet {
    pub palettes: Vec<Palette>,
    pub default: Option<String>,
    pub more_contrast: Vec<(String, Expr)>,
    pub tokens: Vec<(String, Expr)>,
}

/// A selector or at-rule prelude, kept as far as telling the rules apart needs.
#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Space,
    Colon,
    Comma,
    Ident(String),
    Delim(char),
    Str(String),
    At(String),
    Bracket(Vec<Piece>),
    Other,
}

/// Which `:root` a selector names: bare, or with one attribute equal to a value.
#[derive(Debug, PartialEq)]
enum Root {
    Bare,
    Attribute(String, String),
}

pub fn read(css: &str) -> Result<Sheet, String> {
    let mut input = ParserInput::new(css);
    let mut parser = Parser::new(&mut input);
    let mut sheet = Sheet::default();
    read_rules(&mut parser, &mut sheet).map_err(|error| {
        format!(
            "line {}, column {}: {:?}",
            error.location.line + 1,
            error.location.column,
            error.kind
        )
    })?;
    if sheet.palettes.is_empty() {
        return Err("no :root[data-theme] palettes".into());
    }
    if sheet.tokens.is_empty() {
        return Err("no --color-* tokens in an @theme block".into());
    }
    if sheet.default.is_none() {
        return Err("no palette's rule also names a bare :root, so none is the default".into());
    }
    Ok(sheet)
}

fn read_rules<'i>(parser: &mut Parser<'i, '_>, sheet: &mut Sheet) -> Result<(), Fail<'i>> {
    loop {
        let mut prelude = Vec::new();
        let block = loop {
            let token = match parser.next_including_whitespace() {
                Ok(token) => token.clone(),
                Err(_) => break None,
            };
            match token {
                Token::Semicolon => break Some(false),
                Token::CurlyBracketBlock => break Some(true),
                token => prelude.push(piece(parser, token)?),
            }
        };
        match block {
            None => return Ok(()),
            Some(false) => {}
            Some(true) => read_rule(parser, &prelude, sheet)?,
        }
    }
}

fn piece<'i>(parser: &mut Parser<'i, '_>, token: Token<'i>) -> Result<Piece, Fail<'i>> {
    Ok(match token {
        Token::WhiteSpace(_) => Piece::Space,
        Token::Colon => Piece::Colon,
        Token::Comma => Piece::Comma,
        Token::Ident(name) => Piece::Ident(name.to_string()),
        Token::Delim(delim) => Piece::Delim(delim),
        Token::QuotedString(text) => Piece::Str(text.to_string()),
        Token::AtKeyword(name) => Piece::At(name.to_string()),
        Token::SquareBracketBlock => Piece::Bracket(parser.parse_nested_block(|parser| {
            let mut inside = Vec::new();
            while let Ok(token) = parser.next_including_whitespace() {
                let token = token.clone();
                inside.push(piece(parser, token)?);
            }
            Ok(inside)
        })?),
        _ => Piece::Other,
    })
}

fn trimmed(pieces: &[Piece]) -> &[Piece] {
    let start = pieces
        .iter()
        .position(|p| *p != Piece::Space)
        .unwrap_or(pieces.len());
    let end = pieces
        .iter()
        .rposition(|p| *p != Piece::Space)
        .map_or(start, |i| i + 1);
    &pieces[start..end]
}

/// The `:root` a selector names, or `None` for any other selector.
fn root(selector: &[Piece]) -> Option<Root> {
    match trimmed(selector) {
        [Piece::Colon, Piece::Ident(root)] if root == "root" => Some(Root::Bare),
        [Piece::Colon, Piece::Ident(root), Piece::Bracket(inside)] if root == "root" => {
            match trimmed(inside) {
                [Piece::Ident(name), Piece::Delim('='), Piece::Str(value)] => {
                    Some(Root::Attribute(name.clone(), value.clone()))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn read_rule<'i>(
    parser: &mut Parser<'i, '_>,
    prelude: &[Piece],
    sheet: &mut Sheet,
) -> Result<(), Fail<'i>> {
    let prelude = trimmed(prelude);
    if let Some(Piece::At(name)) = prelude.first() {
        if name == "theme" {
            let declarations = declarations(parser, |name| name.starts_with("--color-"))?;
            sheet.tokens.extend(declarations);
        }
        // Any other at-rule's block is skipped whole by the next read.
        return Ok(());
    }
    let Some(roots) = prelude
        .split(|piece| *piece == Piece::Comma)
        .map(root)
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(());
    };
    let declarations = declarations(parser, |name| {
        name.starts_with("--palette-") || name.starts_with("--color-")
    })?;
    if declarations.is_empty() {
        return Ok(());
    }
    let mut themes = Vec::new();
    let mut bare = false;
    for root in roots {
        match root {
            Root::Bare => bare = true,
            Root::Attribute(name, value) if name == "data-theme" => themes.push(value),
            Root::Attribute(name, value) if name == "data-contrast" && value == "more" => {
                if prelude.contains(&Piece::Comma) {
                    return Err(parser.new_custom_error(
                        "more contrast shares its rule with another selector".to_string(),
                    ));
                }
                sheet.more_contrast.extend(declarations);
                return Ok(());
            }
            Root::Attribute(name, value) => {
                return Err(parser.new_custom_error(format!(
                    "palette colours under :root[{name}=\"{value}\"], which this does not read"
                )));
            }
        }
    }
    match themes.as_slice() {
        [] => Err(parser
            .new_custom_error("palette colours on a bare :root, outside any palette".to_string())),
        [theme] => {
            if bare {
                if sheet.default.is_some() {
                    return Err(parser.new_custom_error("two default palettes".to_string()));
                }
                sheet.default = Some(theme.clone());
            }
            if sheet.palettes.iter().any(|palette| palette.name == *theme) {
                return Err(parser.new_custom_error(format!("palette {theme} twice")));
            }
            sheet.palettes.push(Palette {
                name: theme.clone(),
                values: declarations,
            });
            Ok(())
        }
        _ => Err(parser.new_custom_error("several palettes share one rule".to_string())),
    }
}

/// The declarations of the block just read whose names `wanted` accepts, each value parsed whole.
fn declarations<'i>(
    parser: &mut Parser<'i, '_>,
    wanted: impl Fn(&str) -> bool,
) -> Result<Vec<(String, Expr)>, Fail<'i>> {
    parser.parse_nested_block(|parser| {
        let mut found = Vec::new();
        loop {
            let name = match parser.next() {
                Err(_) => return Ok(found),
                Ok(Token::Ident(name)) => name.to_string(),
                // An at-rule (Tailwind's `@apply`) or a nested rule, neither of which sets a
                // custom property on this rule's element: skipped to its `;` or its block.
                Ok(_) => {
                    while let Ok(token) = parser.next() {
                        if matches!(token, Token::Semicolon | Token::CurlyBracketBlock) {
                            break;
                        }
                    }
                    continue;
                }
            };
            parser.parse_until_after(Delimiter::Semicolon, |parser| {
                parser.expect_colon()?;
                if wanted(&name) {
                    let value = expr(parser)?;
                    parser.expect_exhausted()?;
                    found.push((name.clone(), value));
                } else {
                    while parser.next().is_ok() {}
                }
                Ok(())
            })?;
        }
    })
}

fn expr<'i>(parser: &mut Parser<'i, '_>) -> Result<Expr, Fail<'i>> {
    let token = parser.next()?.clone();
    match &token {
        Token::Hash(hex) | Token::IDHash(hex) => match rgb(hex) {
            Some(rgb) => Ok(Expr::Rgb(rgb)),
            None => Err(parser.new_custom_error(format!("#{hex} is not a colour this reads"))),
        },
        Token::Function(name) if name.eq_ignore_ascii_case("light-dark") => parser
            .parse_nested_block(|parser| {
                let light = expr(parser)?;
                parser.expect_comma()?;
                let dark = expr(parser)?;
                parser.expect_exhausted()?;
                Ok(Expr::LightDark(Box::new(light), Box::new(dark)))
            }),
        Token::Function(name) if name.eq_ignore_ascii_case("var") => {
            parser.parse_nested_block(|parser| {
                let name = parser.expect_ident()?.to_string();
                parser.expect_exhausted()?;
                Ok(Expr::Var(name))
            })
        }
        Token::Function(name) if name.eq_ignore_ascii_case("color-mix") => parser
            .parse_nested_block(|parser| {
                parser.expect_ident_matching("in")?;
                parser.expect_ident_matching("oklab")?;
                parser.expect_comma()?;
                let first = expr(parser)?;
                let first_share = parser.try_parse(|parser| parser.expect_percentage()).ok();
                parser.expect_comma()?;
                let second = expr(parser)?;
                let second_share = parser.try_parse(|parser| parser.expect_percentage()).ok();
                parser.expect_exhausted()?;
                let share = match (first_share.map(f64::from), second_share.map(f64::from)) {
                    (Some(first), None) => first,
                    (None, Some(second)) => 1.0 - second,
                    (None, None) => 0.5,
                    (Some(first), Some(second)) if (first + second - 1.0).abs() < 1e-6 => first,
                    (Some(_), Some(_)) => {
                        return Err(parser.new_custom_error(
                            "a colour mix whose shares do not make 100%, which also fades it"
                                .to_string(),
                        ));
                    }
                };
                if !(0.0..=1.0).contains(&share) {
                    return Err(parser.new_custom_error("a share outside 0–100%".to_string()));
                }
                Ok(Expr::Mix {
                    first: Box::new(first),
                    share,
                    second: Box::new(second),
                })
            }),
        _ => Err(parser.new_unexpected_token_error(token)),
    }
}

fn rgb(hex: &str) -> Option<[f64; 3]> {
    let digits: Vec<u8> = hex
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect::<Option<_>>()?;
    let channels: [u8; 3] = match digits.as_slice() {
        [r, g, b] => [r * 17, g * 17, b * 17],
        [r1, r0, g1, g0, b1, b0] => [r1 * 16 + r0, g1 * 16 + g0, b1 * 16 + b0],
        _ => return None,
    };
    Some(channels.map(|c| f64::from(c) / 255.0))
}

fn linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn gamma(c: f64) -> f64 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

type Matrix = [[f64; 3]; 3];

fn times(matrix: &Matrix, v: [f64; 3]) -> [f64; 3] {
    matrix.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

// The conversions of CSS Color 4's sample code (https://www.w3.org/TR/css-color-4/#color-conversion-code),
// in f64, which Chromium's mixes match to the last 8-bit step.
#[allow(
    clippy::excessive_precision,
    reason = "the specification's digits, as written"
)]
const LINEAR_SRGB_TO_XYZ: Matrix = [
    [
        0.412_390_799_265_959_34,
        0.357_584_339_383_878,
        0.180_480_788_401_834_3,
    ],
    [
        0.212_639_005_871_510_27,
        0.715_168_678_767_756,
        0.072_192_315_360_733_71,
    ],
    [
        0.019_330_818_715_591_82,
        0.119_194_779_794_625_98,
        0.950_532_152_249_660_7,
    ],
];
#[allow(
    clippy::excessive_precision,
    reason = "the specification's digits, as written"
)]
const XYZ_TO_LINEAR_SRGB: Matrix = [
    [
        3.240_969_941_904_522_6,
        -1.537_383_177_570_094,
        -0.498_610_760_293_003_4,
    ],
    [
        -0.969_243_636_280_879_6,
        1.875_967_501_507_720_2,
        0.041_555_057_407_175_59,
    ],
    [
        0.055_630_079_696_993_66,
        -0.203_976_958_888_976_52,
        1.056_971_514_242_878_6,
    ],
];
#[allow(
    clippy::excessive_precision,
    reason = "the specification's digits, as written"
)]
const XYZ_TO_LMS: Matrix = [
    [
        0.819_022_437_996_703,
        0.361_906_260_052_890_4,
        -0.128_873_781_520_987_9,
    ],
    [
        0.032_983_653_932_388_5,
        0.929_286_861_586_343_4,
        0.036_144_666_350_642_4,
    ],
    [
        0.048_177_189_359_624_2,
        0.264_239_531_752_730_8,
        0.633_547_828_469_430_9,
    ],
];
#[allow(
    clippy::excessive_precision,
    reason = "the specification's digits, as written"
)]
const LMS_TO_XYZ: Matrix = [
    [
        1.226_879_875_845_924_3,
        -0.557_814_994_460_217_1,
        0.281_391_045_665_964_7,
    ],
    [
        -0.040_575_745_214_800_8,
        1.112_286_803_280_317,
        -0.071_711_058_065_516_4,
    ],
    [
        -0.076_372_936_674_660_1,
        -0.421_493_332_402_243_2,
        1.586_924_019_836_781_6,
    ],
];
#[allow(
    clippy::excessive_precision,
    reason = "the specification's digits, as written"
)]
const LMS_TO_OKLAB: Matrix = [
    [
        0.210_454_268_309_314,
        0.793_617_774_702_305_4,
        -0.004_072_043_011_619_3,
    ],
    [
        1.977_998_532_431_168_4,
        -2.428_592_242_048_579_9,
        0.450_593_709_617_411,
    ],
    [
        0.025_904_042_465_547_8,
        0.782_771_712_457_529_6,
        -0.808_675_754_923_077_4,
    ],
];
#[allow(
    clippy::excessive_precision,
    reason = "the specification's digits, as written"
)]
const OKLAB_TO_LMS: Matrix = [
    [1.0, 0.396_337_777_376_174_9, 0.215_803_757_309_913_6],
    [1.0, -0.105_561_345_815_658_6, -0.063_854_172_825_813_3],
    [1.0, -0.089_484_177_529_811_9, -1.291_485_548_019_409_2],
];

fn oklab(rgb: [f64; 3]) -> [f64; 3] {
    let lms = times(&XYZ_TO_LMS, times(&LINEAR_SRGB_TO_XYZ, rgb.map(linear)));
    times(&LMS_TO_OKLAB, lms.map(f64::cbrt))
}

/// Oklab to sRGB, each channel clipped into the gamut.
fn srgb(lab: [f64; 3]) -> [f64; 3] {
    let lms = times(&OKLAB_TO_LMS, lab).map(|c| c * c * c);
    times(&XYZ_TO_LINEAR_SRGB, times(&LMS_TO_XYZ, lms)).map(|c| gamma(c.clamp(0.0, 1.0)))
}

/// How deep `var()`s may refer to one another before the chain is taken for a cycle.
const MAX_REFERENCES: usize = 16;

fn eval(
    expr: &Expr,
    values: &HashMap<&str, &Expr>,
    dark: bool,
    depth: usize,
) -> Result<[f64; 3], String> {
    match expr {
        Expr::Rgb(rgb) => Ok(*rgb),
        Expr::LightDark(light, dark_value) => {
            eval(if dark { dark_value } else { light }, values, dark, depth)
        }
        Expr::Var(name) => {
            if depth == MAX_REFERENCES {
                return Err(format!("{name} refers to itself"));
            }
            let value = values
                .get(name.as_str())
                .ok_or_else(|| format!("{name} is not set"))?;
            eval(value, values, dark, depth + 1)
        }
        Expr::Mix {
            first,
            share,
            second,
        } => {
            let first = oklab(eval(first, values, dark, depth)?);
            let second = oklab(eval(second, values, dark, depth)?);
            Ok(srgb(std::array::from_fn(|i| {
                first[i] * share + second[i] * (1.0 - share)
            })))
        }
    }
}

fn variant(name: &str) -> Result<String, String> {
    let mut chars = name.chars();
    match chars.next() {
        Some(first)
            if first.is_ascii_lowercase()
                && chars
                    .clone()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) =>
        {
            Ok(first.to_ascii_uppercase().to_string() + chars.as_str())
        }
        _ => Err(format!("palette name {name:?} is not a lowercase word")),
    }
}

fn field(token: &str) -> Result<String, String> {
    let name = token
        .strip_prefix("--color-")
        .expect("tokens are --color-*");
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        || name.starts_with(|c: char| c.is_ascii_digit())
    {
        return Err(format!("token {token} does not make a field name"));
    }
    Ok(name.replace('-', "_"))
}

/// The Rust the app includes: the `Palette` enum, the `Tokens` struct, and every token resolved.
pub fn rust(sheet: &Sheet) -> Result<String, String> {
    let default = sheet.default.as_deref().expect("read() requires a default");
    let variants = sheet
        .palettes
        .iter()
        .map(|palette| variant(&palette.name))
        .collect::<Result<Vec<_>, _>>()?;
    let fields = sheet
        .tokens
        .iter()
        .map(|(token, _)| field(token))
        .collect::<Result<Vec<_>, _>>()?;
    let count = sheet.palettes.len();

    let mut out = String::new();
    let o = &mut out;
    writeln!(
        o,
        "// Generated by build.rs from client/packages/app/src/styles.css."
    )
    .unwrap();
    writeln!(o).unwrap();
    writeln!(
        o,
        "/// A palette of `styles.css`, named there by `data-theme`, in the order it lists them."
    )
    .unwrap();
    writeln!(o, "#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]").unwrap();
    writeln!(o, "pub enum Palette {{").unwrap();
    for variant in &variants {
        writeln!(o, "    {variant},").unwrap();
    }
    writeln!(o, "}}\n\nimpl Palette {{").unwrap();
    writeln!(o, "    pub const ALL: [Palette; {count}] = [").unwrap();
    for variant in &variants {
        writeln!(o, "        Palette::{variant},").unwrap();
    }
    writeln!(o, "    ];").unwrap();
    writeln!(
        o,
        "    pub const DEFAULT: Palette = Palette::{};",
        variant(default)?
    )
    .unwrap();
    writeln!(o).unwrap();
    writeln!(
        o,
        "    /// The name `styles.css` and the stored setting know it by."
    )
    .unwrap();
    writeln!(
        o,
        "    pub fn name(self) -> &'static str {{\n        match self {{"
    )
    .unwrap();
    for (variant, palette) in variants.iter().zip(&sheet.palettes) {
        writeln!(o, "            Palette::{variant} => {:?},", palette.name).unwrap();
    }
    writeln!(o, "        }}\n    }}\n").unwrap();
    writeln!(
        o,
        "    pub fn tokens(self, scheme: Scheme, contrast: Contrast) -> &'static Tokens {{"
    )
    .unwrap();
    writeln!(
        o,
        "        &TOKENS[self as usize][scheme as usize][contrast as usize]\n    }}\n}}\n"
    )
    .unwrap();

    writeln!(
        o,
        "/// Every `--color-*` token of `styles.css`'s `@theme`, resolved for one palette, scheme,"
    )
    .unwrap();
    writeln!(o, "/// and contrast.").unwrap();
    writeln!(o, "#[derive(Clone, Copy, Debug, PartialEq)]").unwrap();
    writeln!(o, "pub struct Tokens {{").unwrap();
    for ((token, _), field) in sheet.tokens.iter().zip(&fields) {
        writeln!(o, "    /// `{token}`\n    pub {field}: Rgba,").unwrap();
    }
    writeln!(o, "}}\n").unwrap();
    writeln!(o, "impl Tokens {{").unwrap();
    writeln!(
        o,
        "    /// The token `styles.css` names `--color-<name>`; `None` for a name it does not have."
    )
    .unwrap();
    writeln!(
        o,
        "    pub fn named(&self, name: &str) -> Option<Rgba> {{\n        match name {{"
    )
    .unwrap();
    for ((token, _), field) in sheet.tokens.iter().zip(&fields) {
        let name = token
            .strip_prefix("--color-")
            .expect("tokens are --color-*");
        writeln!(o, "            {name:?} => Some(self.{field}),").unwrap();
    }
    writeln!(o, "            _ => None,\n        }}\n    }}\n}}\n").unwrap();

    writeln!(o, "static TOKENS: [[[Tokens; 2]; 2]; {count}] = [").unwrap();
    for palette in &sheet.palettes {
        writeln!(o, "    [").unwrap();
        for dark in [false, true] {
            writeln!(o, "        [").unwrap();
            for more in [false, true] {
                let mut values: HashMap<&str, &Expr> = palette
                    .values
                    .iter()
                    .map(|(name, value)| (name.as_str(), value))
                    .collect();
                if more {
                    values.extend(
                        sheet
                            .more_contrast
                            .iter()
                            .map(|(name, value)| (name.as_str(), value)),
                    );
                }
                writeln!(o, "            Tokens {{").unwrap();
                for ((token, value), field) in sheet.tokens.iter().zip(&fields) {
                    let [r, g, b] = eval(value, &values, dark, 0)
                        .map(|rgb| rgb.map(|c| c as f32))
                        .map_err(|error| format!("{token} in palette {}: {error}", palette.name))?;
                    writeln!(
                        o,
                        "                {field}: Rgba {{ r: {r:?}, g: {g:?}, b: {b:?}, a: 1.0 }},"
                    )
                    .unwrap();
                }
                writeln!(o, "            }},").unwrap();
            }
            writeln!(o, "        ],").unwrap();
        }
        writeln!(o, "    ],").unwrap();
    }
    writeln!(o, "];").unwrap();
    Ok(out)
}
