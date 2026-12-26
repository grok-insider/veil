//! Putting one colour over another, in whole numbers: the same comes out wherever it is done.

/// The strength at which a colour hides what is below it.
pub(crate) const WHOLE: u32 = 255 * 255;

/// Put `color` over `pixel`, with a strength of up to [`WHOLE`].
pub(crate) fn over(pixel: &mut [u8; 4], color: [u8; 3], strength: u32) {
    if strength == WHOLE {
        *pixel = [color[0], color[1], color[2], 255];
        return;
    }
    let below = u32::from(pixel[3]);
    if below == 255 {
        for (old, new) in pixel.iter_mut().zip(color) {
            let sum = u32::from(new) * strength + u32::from(*old) * (WHOLE - strength);
            *old = ((sum + WHOLE / 2) / WHOLE) as u8;
        }
        return;
    }
    let (new, old) = (strength * 255, below * (WHOLE - strength));
    let both = new + old;
    if both == 0 {
        return;
    }
    for (channel, color) in pixel.iter_mut().zip(color) {
        let sum = u32::from(color) * new + u32::from(*channel) * old;
        *channel = ((sum + both / 2) / both) as u8;
    }
    pixel[3] = ((both + WHOLE / 2) / WHOLE) as u8;
}

/// What a marker leaves of a surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Marker {
    /// Takes light away, so dark letters stay dark.
    OnLight,
    /// Adds light, so light letters stay light.
    OnDark,
}

/// Put `color` over `pixel` as a marker does.
pub(crate) fn mark(pixel: &mut [u8; 4], color: [u8; 3], strength: u32, marker: Marker) {
    let below = u32::from(pixel[3]);
    let mut mixed = color;
    for (mixed, old) in mixed.iter_mut().zip(&*pixel) {
        let (new, old) = (u32::from(*mixed), u32::from(*old));
        let product = (new * old + 127) / 255;
        let marked = match marker {
            Marker::OnLight => product,
            Marker::OnDark => new + old - product,
        };
        *mixed = ((marked * below + new * (255 - below) + 127) / 255) as u8;
    }
    over(pixel, mixed, strength);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_over_nothing_and_over_half_of_something_stay_what_they_are() {
        let mut pixel = [0; 4];
        over(&mut pixel, [247, 209, 84], 102 * 255);
        assert_eq!(pixel, [247, 209, 84, 102]);
        over(&mut pixel, [247, 209, 84], 102 * 255);
        assert_eq!(pixel, [247, 209, 84, 163]);
        over(&mut pixel, [1, 2, 3], WHOLE);
        assert_eq!(pixel, [1, 2, 3, 255]);
    }

    #[test]
    fn a_colour_does_not_depend_on_how_strong_the_one_below_was() {
        for below in 0..=255 {
            for strength in [0, 1, 255, 6_000, 32_512, 65_000, WHOLE] {
                let mut pixel = [200, 100, 50, below];
                over(&mut pixel, [200, 100, 50], strength);
                if pixel[3] > 0 {
                    assert_eq!(&pixel[..3], [200, 100, 50], "{below} {strength}");
                }
                assert!(pixel[3] >= below);
            }
        }
    }

    #[test]
    fn letters_keep_their_colour_under_a_marker() {
        let yellow = [247, 209, 84];
        let marked = |pixel: [u8; 3], marker| {
            let mut pixel = [pixel[0], pixel[1], pixel[2], 255];
            mark(&mut pixel, yellow, 87 * 255, marker);
            pixel
        };
        assert_eq!(marked([0; 3], Marker::OnLight), [0, 0, 0, 255]);
        assert_eq!(marked([255; 3], Marker::OnLight), [252, 239, 197, 255]);
        assert_eq!(marked([255; 3], Marker::OnDark), [255; 4]);
        assert_eq!(marked([0; 3], Marker::OnDark), [84, 71, 29, 255]);
        let mut nothing = [0; 4];
        mark(&mut nothing, yellow, 102 * 255, Marker::OnLight);
        assert_eq!(nothing, [247, 209, 84, 102]);
    }
}
