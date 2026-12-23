//! One accent colour on neutral greys. With the user's system colours, as in
//! Material You, the accent comes from the system. Each role has a fixed
//! lightness, so everything stays readable whatever that colour is.
use slint::Color;

/// Asks for the app's own orange instead of the system's colour.
pub const OWN: Color = Color::from_rgb_u8(0xf0, 0x4e, 0x23);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colors {
    pub bg: Color,
    /// Under the pointer, or chosen.
    pub raised: Color,
    pub line: Color,
    pub edge: Color,
    pub text: Color,
    pub soft: Color,
    /// For the time left and switches, never for words.
    pub accent: Color,
}

pub fn derive(seed: Color, dark: bool) -> Colors {
    let (strong, hue) = chroma_and_hue(seed);
    // A grey system colour stays grey. Others get enough colour to be seen.
    let strong = if strong < 0.02 { strong } else { strong.clamp(0.09, 0.17) };
    let pick = |light: f32, dark_tone: f32| if dark { dark_tone } else { light };
    let grey = |light: f32, dark_tone: f32| tone(pick(light, dark_tone), 0.003, 4.9);
    Colors {
        bg: grey(100.0, 6.0),
        raised: grey(95.5, 14.0),
        line: grey(91.0, 18.0),
        edge: grey(56.0, 50.0),
        text: grey(7.0, 95.0),
        soft: grey(40.0, 66.0),
        accent: if seed == OWN { OWN } else { tone(pick(50.0, 66.0), strong, hue) },
    }
}

fn linear(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// In OKLCH, where equal steps look equal to people.
fn chroma_and_hue(color: Color) -> (f32, f32) {
    let c = color.to_argb_u8();
    let (r, g, b) = (linear(c.red), linear(c.green), linear(c.blue));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
    let b = 0.025_904_04 * l + 0.782_771_77 * m - 0.808_675_77 * s;
    (a.hypot(b), b.atan2(a))
}

/// A colour of this lightness, from 0 (black) to 100 (white), with as much of
/// the chroma as a screen can show.
fn tone(lightness: f32, chroma: f32, hue: f32) -> Color {
    let l = (lightness + 16.0) / 116.0;
    let mut chroma = chroma;
    loop {
        let (a, b) = (chroma * hue.cos(), chroma * hue.sin());
        let x = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let y = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
        let z = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        let rgb = [
            4.076_741_7 * x - 3.307_711_6 * y + 0.230_969_94 * z,
            -1.268_438 * x + 2.609_757_4 * y - 0.341_319_38 * z,
            -0.004_196_086_3 * x - 0.703_418_6 * y + 1.707_614_7 * z,
        ];
        if chroma < 0.002 || rgb.iter().all(|c| (-0.0005..=1.0005).contains(c)) {
            let [r, g, b] = rgb.map(|c| {
                let c = c.clamp(0.0, 1.0);
                let c = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
                (c * 255.0).round() as u8
            });
            return Color::from_rgb_u8(r, g, b);
        }
        chroma *= 0.94;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color, b: Color) -> f32 {
        let light = |c: Color| {
            let c = c.to_argb_u8();
            0.2126 * linear(c.red) + 0.7152 * linear(c.green) + 0.0722 * linear(c.blue) + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn text_is_readable_with_every_system_colour() {
        let white = Color::from_rgb_u8(255, 255, 255);
        let steps = || (0..=255).step_by(51);
        let seeds = steps().flat_map(|r| steps().flat_map(move |g| steps().map(move |b| Color::from_rgb_u8(r, g, b))));
        for seed in seeds.chain([OWN]) {
            for dark in [false, true] {
                let c = derive(seed, dark);
                for (name, a, b, least) in [
                    ("text", c.text, c.bg, 7.0),
                    ("text on raised", c.text, c.raised, 7.0),
                    ("soft", c.soft, c.bg, 4.5),
                    ("soft on raised", c.soft, c.raised, 4.5),
                    ("edges", c.edge, c.bg, 3.0),
                    ("the time left", c.accent, c.bg, 3.0),
                    ("a switch's knob", if dark { c.bg } else { white }, c.accent, 3.0),
                ] {
                    let got = contrast(a, b);
                    assert!(got >= least, "{name} has {got} with {seed:?}, dark {dark}");
                }
            }
        }
    }
}
