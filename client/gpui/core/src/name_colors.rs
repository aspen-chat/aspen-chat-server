//! The colours names are drawn in (`nameColors.ts`, `nameHue.ts`). A role carries only a hue, 0
//! to 359 around HSV's wheel (0 red, 120 green, 240 blue); the saturation and lightness are
//! chosen here, so that every hue reads in every palette and both schemes. Each hue is drawn in
//! OKLCH, whose lightness is perceptual, at the OKLCH hue of HSV's fully saturated colour of that
//! hue, so the colour is the one the hue names. It starts from one lightness and the chroma it
//! aims for, the chroma lowered where sRGB cannot show it, and then darkens (in light mode) or
//! lightens (in dark mode) until it reaches [`MIN_CONTRAST`] against the hardest ground a name
//! sits on. Both clients draw the same colours: `spec/name_color_vectors.json` holds them.

use aspen_wire::RoleId;
use aspen_wire::message_enum::{Role, User};

/// WCAG's minimum contrast for text, with a little room for rounding.
pub const MIN_CONTRAST: f64 = 4.6;

/// An sRGB colour, a byte a channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub [u8; 3]);

impl Rgb {
    /// As `#rrggbb`.
    pub fn hex(self) -> String {
        let [r, g, b] = self.0;
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    /// As one number, `0xrrggbb`.
    pub fn packed(self) -> u32 {
        let [r, g, b] = self.0;
        (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
    }

    /// Its WCAG relative luminance.
    pub fn luminance(self) -> f64 {
        let [r, g, b] = self.0.map(|channel| decode(f64::from(channel) / 255.));
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
}

/// The relative luminance of the darkest light-scheme ground among the palettes (Dusk's hover).
const DARKEST_LIGHT_GROUND: Rgb = Rgb([0xe3, 0xe0, 0xf0]);
/// The relative luminance of the lightest dark-scheme ground (Aspen's dark `accent-soft`).
const LIGHTEST_DARK_GROUND: Rgb = Rgb([0x06, 0x4e, 0x3b]);

struct Scheme {
    /// The OKLCH lightness each hue starts from.
    lightness: f64,
    /// The chroma each hue aims for.
    chroma: f64,
    /// Which way lightness moves until the colour reads: down on light grounds, up on dark.
    step: f64,
    /// The hardest ground the colour must read on.
    ground: Rgb,
}

const LIGHT: Scheme = Scheme {
    lightness: 0.56,
    chroma: 0.16,
    step: -0.005,
    ground: DARKEST_LIGHT_GROUND,
};

const DARK: Scheme = Scheme {
    lightness: 0.78,
    chroma: 0.13,
    step: 0.005,
    ground: LIGHTEST_DARK_GROUND,
};

/// The two colours of one hue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HueColors {
    pub light: Rgb,
    pub dark: Rgb,
}

/// The colours a name of HSV hue `hue` is drawn in, on light grounds and on dark. Any whole
/// number of degrees is taken round the wheel.
pub fn hue_colors(hue: i32) -> HueColors {
    let angle = oklch_hue_of_hsv(f64::from(hue.rem_euclid(360)));
    HueColors {
        light: color_for(angle, &LIGHT),
        dark: color_for(angle, &DARK),
    }
}

/// The WCAG contrast ratio of two relative luminances.
pub fn contrast(a: f64, b: f64) -> f64 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The hue a person's name is drawn in, or `None` for none (`nameHueOf`). A deployment role's
/// hue (`nameHue`, which the server keeps) shows everywhere and wins; otherwise, within a
/// community, the hue of the highest role they hold there that has one. `roles` are the
/// community's, lowest first, and `held` the ids of those the person holds; outside a community
/// pass neither.
pub fn name_hue_of(user: Option<&User>, roles: &[&Role], held: &[RoleId]) -> Option<i16> {
    if let Some(hue) = user.and_then(|user| user.name_hue) {
        return Some(hue);
    }
    roles
        .iter()
        .rev()
        .find(|role| role.hue.is_some() && held.contains(&role.id))
        .and_then(|role| role.hue)
}

/// The highest role shown apart in the member list that a member holds, or `None` for none: the
/// group they are listed under while online (`shownApartRole`). `roles` are lowest first.
pub fn shown_apart_role<'a>(roles: &[&'a Role], held: &[RoleId]) -> Option<&'a Role> {
    roles
        .iter()
        .rev()
        .find(|role| role.hoist && held.contains(&role.id))
        .copied()
}

fn color_for(hue: f64, scheme: &Scheme) -> Rgb {
    let ground = scheme.ground.luminance();
    let mut lightness = scheme.lightness;
    loop {
        let chroma = gamut_chroma(lightness, hue, scheme.chroma);
        let color = to_rgb(oklch_to_linear(lightness, chroma, hue));
        if contrast(color.luminance(), ground) >= MIN_CONTRAST || lightness <= 0. || lightness >= 1.
        {
            return color;
        }
        lightness += scheme.step;
    }
}

/// The most chroma up to `wanted` that sRGB can show at this lightness and hue.
fn gamut_chroma(lightness: f64, hue: f64, wanted: f64) -> f64 {
    if in_gamut(oklch_to_linear(lightness, wanted, hue)) {
        return wanted;
    }
    let (mut low, mut high) = (0., wanted);
    for _ in 0..20 {
        let middle = (low + high) / 2.;
        if in_gamut(oklch_to_linear(lightness, middle, hue)) {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

/// The OKLCH hue, in degrees, of HSV's colour of hue `hue` at full saturation and value.
fn oklch_hue_of_hsv(hue: f64) -> f64 {
    let channel = |n: f64| {
        let k = (n + hue / 60.) % 6.;
        1. - 0f64.max(k.min(4. - k).min(1.))
    };
    let [r, g, b] = [channel(5.), channel(3.), channel(1.)].map(decode);
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
    let bb = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
    (bb.atan2(a).to_degrees() + 360.) % 360.
}

/// An sRGB channel, 0 to 1, made linear.
fn decode(encoded: f64) -> f64 {
    if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// OKLCH to linear sRGB, by Björn Ottosson's OKLab matrices.
fn oklch_to_linear(lightness: f64, chroma: f64, hue: f64) -> [f64; 3] {
    let radians = hue.to_radians();
    let a = chroma * radians.cos();
    let b = chroma * radians.sin();
    let l = (lightness + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (lightness - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (lightness - 0.0894841775 * a - 1.291485548 * b).powi(3);
    [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
    ]
}

fn in_gamut(color: [f64; 3]) -> bool {
    color
        .iter()
        .all(|channel| *channel >= -1e-6 && *channel <= 1. + 1e-6)
}

fn to_rgb(color: [f64; 3]) -> Rgb {
    Rgb(color.map(|channel| {
        let clamped = channel.clamp(0., 1.);
        let encoded = if clamped <= 0.0031308 {
            12.92 * clamped
        } else {
            1.055 * clamped.powf(1. / 2.4) - 0.055
        };
        (encoded * 255.).round() as u8
    }))
}

#[cfg(test)]
mod tests {
    use super::{DARK, LIGHT, MIN_CONTRAST, contrast, hue_colors};

    #[derive(serde::Deserialize)]
    struct Vector {
        hue: i32,
        light: String,
        dark: String,
    }

    #[test]
    fn every_hue_is_drawn_as_the_shared_vectors_say() {
        let vectors: Vec<Vector> =
            serde_json::from_str(include_str!("../../../../spec/name_color_vectors.json")).unwrap();
        assert_eq!(vectors.len(), 360);
        for vector in vectors {
            let colors = hue_colors(vector.hue);
            assert_eq!(colors.light.hex(), vector.light, "light {}", vector.hue);
            assert_eq!(colors.dark.hex(), vector.dark, "dark {}", vector.hue);
        }
    }

    #[test]
    fn every_hue_reads_on_its_hardest_ground() {
        for hue in 0..360 {
            let colors = hue_colors(hue);
            for (color, scheme) in [(colors.light, &LIGHT), (colors.dark, &DARK)] {
                let ratio = contrast(color.luminance(), scheme.ground.luminance());
                assert!(ratio >= MIN_CONTRAST, "hue {hue} reads at {ratio}");
            }
        }
    }

    #[test]
    fn hues_past_the_wheel_wrap_round_it() {
        assert_eq!(hue_colors(360), hue_colors(0));
        assert_eq!(hue_colors(-30), hue_colors(330));
    }
}
