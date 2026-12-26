//! The layouts in which Windows programs hand each other pictures and files over the clipboard.

const DIB_HEADER: usize = 40;
const BITS_PER_PIXEL: u16 = 32;

/// How many bytes `write_dib` needs. `None` for a picture that Windows cannot describe.
pub fn dib_len(width: u32, height: u32) -> Option<usize> {
    let pixels = (u64::from(width) * u64::from(height)).saturating_mul(4);
    // Its header has room for this much and no more.
    let pixels = u32::try_from(pixels).ok()?;
    (pixels > 0).then_some(DIB_HEADER + pixels as usize)
}

/// Write `rgba` as a `CF_DIB`: a header, and the rows from the bottom up as blue, green, red and
/// alpha. `out` has `dib_len` bytes.
pub fn write_dib(width: u32, height: u32, rgba: &[u8], out: &mut [u8]) {
    let (header, pixels) = out.split_at_mut(DIB_HEADER);
    header.fill(0);
    header[..4].copy_from_slice(&(DIB_HEADER as u32).to_le_bytes());
    header[4..8].copy_from_slice(&width.to_le_bytes());
    header[8..12].copy_from_slice(&height.to_le_bytes());
    header[12..14].copy_from_slice(&1u16.to_le_bytes());
    header[14..16].copy_from_slice(&BITS_PER_PIXEL.to_le_bytes());
    header[20..24].copy_from_slice(&(pixels.len() as u32).to_le_bytes());

    let row = width as usize * 4;
    for (out, rgba) in pixels
        .chunks_exact_mut(row)
        .rev()
        .zip(rgba.chunks_exact(row))
    {
        let (out, rgba) = (out.as_chunks_mut::<4>().0, rgba.as_chunks::<4>().0);
        for (to, [r, g, b, a]) in out.iter_mut().zip(rgba) {
            *to = [*b, *g, *r, *a];
        }
    }
}

/// The image file inside a `CF_DIB` or `CF_DIBV5` block, which is a BMP file without its first
/// bytes. `None` when the block is not as big as its header makes it, or packed in a way that no
/// program uses here.
pub fn image_file(dib: &[u8]) -> Option<Vec<u8>> {
    const RGB: u32 = 0;
    const MASKS: u32 = 3;
    const JPEG: u32 = 4;
    const PNG: u32 = 5;
    const ALPHA_MASK: usize = 52;
    const FILE_HEADER: usize = 14;

    let word = |at: usize| Some(u32::from_le_bytes(*dib.get(at..)?.first_chunk()?));
    let header = word(0)? as usize;
    let (width, height) = (word(4)? as i32, word(8)? as i32);
    let bits = word(12)? >> 16;
    let (packing, size, colours) = (word(16)?, word(20)?, word(32)?);
    if header < DIB_HEADER {
        return None;
    }

    // The colour masks are part of a longer header. Some programs repeat them after it.
    let after_header = dib.get(header..)?;
    let repeated = after_header
        .get(..12)
        .is_some_and(|after| Some(after) == dib.get(40..52));
    let masks = match packing {
        MASKS if header == DIB_HEADER || repeated => 12,
        _ => 0,
    };
    let colours = match (colours, bits) {
        (0, 1..=8) => 1 << bits,
        (colours, _) => colours as usize,
    };
    let start = header
        .checked_add(masks)?
        .checked_add(colours.checked_mul(4)?)?;
    let picture = dib.get(start..)?;
    if matches!(packing, JPEG | PNG) {
        return Some(picture.get(..size as usize)?.to_vec());
    }
    if !matches!(packing, RGB | MASKS) {
        return None;
    }

    // Every row takes a multiple of four bytes.
    let row = (u64::from(u32::try_from(width).ok()?) * u64::from(bits)).div_ceil(32) * 4;
    let rows = row.checked_mul(u64::from(height.unsigned_abs()))?;
    let pixels = picture.get(..usize::try_from(rows).ok()?)?;

    let mut file = Vec::with_capacity(FILE_HEADER + start + pixels.len());
    file.extend(b"BM");
    // The size of the file, which nobody reads, and four bytes without a meaning.
    file.extend([0; 8]);
    file.extend(((FILE_HEADER + start) as u32).to_le_bytes());
    file.extend(&dib[..start + pixels.len()]);
    // Many a program announces alpha and leaves it at zero, for a picture that is all there.
    let alpha = word(ALPHA_MASK).filter(|_| packing == MASKS && header > ALPHA_MASK);
    if let Some(mask) = alpha.filter(|mask| *mask != 0) {
        let seen = |pixel: &[u8; 4]| u32::from_le_bytes(*pixel) & mask != 0;
        if bits != 32 || !pixels.as_chunks().0.iter().any(seen) {
            file[FILE_HEADER + ALPHA_MASK..][..4].fill(0);
        }
    }
    Some(file)
}

/// A `CF_HDROP` block that names one file, `path` in UTF-16: a header, the list of files, each with
/// a zero at its end, and one more zero.
pub fn file_list(path: impl IntoIterator<Item = u16>) -> Vec<u8> {
    const HEADER: u32 = 20;
    const NO_POINT: [u32; 3] = [0; 3];
    const WIDE: u32 = 1;
    let [x, y, in_frame] = NO_POINT;
    [HEADER, x, y, in_frame, WIDE]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .chain(path.into_iter().chain([0, 0]).flat_map(u16::to_le_bytes))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RGB: u32 = 0;
    const MASKS: u32 = 3;

    /// A block with a header of `header` bytes and then `rest`.
    fn dib(header: u32, size: [i32; 2], bits: u16, packing: u32, rest: &[u8]) -> Vec<u8> {
        let mut dib = vec![0; header as usize];
        dib[..4].copy_from_slice(&header.to_le_bytes());
        dib[4..8].copy_from_slice(&size[0].to_le_bytes());
        dib[8..12].copy_from_slice(&size[1].to_le_bytes());
        dib[12] = 1;
        dib[14..16].copy_from_slice(&bits.to_le_bytes());
        dib[16..20].copy_from_slice(&packing.to_le_bytes());
        dib.extend(rest);
        dib
    }

    fn masks(masks: &[u32]) -> Vec<u8> {
        masks.iter().flat_map(|mask| mask.to_le_bytes()).collect()
    }

    fn picture(dib: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
        let image = image::load_from_memory(&image_file(dib)?)
            .ok()?
            .into_rgba8();
        Some((image.width(), image.height(), image.into_raw()))
    }

    #[test]
    fn a_picture_comes_back_as_it_went() {
        let rgba = [
            229, 72, 77, 255, 156, 196, 255, 255, 1, 2, 3, 255, //
            61, 188, 128, 255, 245, 166, 35, 255, 4, 5, 6, 255,
        ];
        let mut dib = vec![0xAA; dib_len(3, 2).unwrap()];
        write_dib(3, 2, &rgba, &mut dib);
        assert_eq!(picture(&dib), Some((3, 2, rgba.to_vec())));
    }

    #[test]
    fn a_picture_too_big_for_the_header_is_not_written() {
        assert_eq!(dib_len(3840, 2160), Some(40 + 3840 * 2160 * 4));
        assert_eq!(dib_len(0, 10), None);
        assert_eq!(dib_len(u32::MAX, 1), None);
        assert_eq!(dib_len(u32::MAX, u32::MAX), None);
    }

    #[test]
    fn every_kind_of_bitmap_is_read() {
        let red = vec![255, 0, 0, 255];
        let one = |dib: Vec<u8>| picture(&dib).map(|(_, _, rgba)| rgba);

        assert_eq!(
            one(dib(40, [1, 1], 32, RGB, &[0, 0, 255, 0])),
            Some(red.clone())
        );
        assert_eq!(
            one(dib(40, [1, 1], 24, RGB, &[0, 0, 255, 0])),
            Some(red.clone())
        );
        assert_eq!(
            one(dib(40, [1, 1], 16, RGB, &[0, 0x7C, 0, 0])),
            Some(red.clone())
        );

        // The masks say which byte is red.
        let bgr = [masks(&[0xFF_0000, 0xFF00, 0xFF]), vec![50, 100, 200, 0]].concat();
        let rgb = [masks(&[0xFF, 0xFF00, 0xFF_0000]), vec![200, 100, 50, 0]].concat();
        assert_eq!(
            one(dib(40, [1, 1], 32, MASKS, &bgr)),
            Some(vec![200, 100, 50, 255])
        );
        assert_eq!(
            one(dib(40, [1, 1], 32, MASKS, &rgb)),
            Some(vec![200, 100, 50, 255])
        );
        let five_six_five = [masks(&[0xF800, 0x07E0, 0x001F]), vec![0, 0xF8, 0, 0]].concat();
        assert_eq!(
            one(dib(40, [1, 1], 16, MASKS, &five_six_five)),
            Some(red.clone())
        );

        // Eight bits with a palette, whole or cut short.
        let mut palette = vec![0; 256 * 4];
        palette[7 * 4..][..4].copy_from_slice(&[0, 0, 255, 0]);
        let whole = [palette.clone(), vec![7, 0, 0, 0]].concat();
        assert_eq!(one(dib(40, [1, 1], 8, RGB, &whole)), Some(red.clone()));
        let mut short = dib(
            40,
            [1, 1],
            8,
            RGB,
            &[&palette[..8 * 4], &[7, 0, 0, 0]].concat(),
        );
        short[32] = 8;
        assert_eq!(one(short), Some(red.clone()));

        // From the top down.
        let rows = dib(40, [1, -2], 32, RGB, &[0, 0, 255, 0, 255, 0, 0, 0]);
        assert_eq!(
            picture(&rows),
            Some((1, 2, vec![255, 0, 0, 255, 0, 0, 255, 255]))
        );
    }

    #[test]
    fn the_masks_of_a_long_header_are_read_wherever_they_are() {
        let colours = masks(&[0xFF, 0xFF00, 0xFF_0000]);
        let long = |alpha: u32, rest: &[u8]| {
            let mut dib = dib(124, [2, 1], 32, MASKS, rest);
            dib[40..52].copy_from_slice(&colours);
            dib[52..56].copy_from_slice(&alpha.to_le_bytes());
            dib
        };
        let pixels = [200, 100, 50, 128, 1, 2, 3, 255];
        let expected =
            |alphas: [u8; 2]| Some((2, 1, vec![200, 100, 50, alphas[0], 1, 2, 3, alphas[1]]));
        assert_eq!(picture(&long(0xFF00_0000, &pixels)), expected([128, 255]));
        let repeated = [&colours[..], &pixels].concat();
        assert_eq!(picture(&long(0xFF00_0000, &repeated)), expected([128, 255]));
        assert_eq!(picture(&long(0, &pixels)), expected([255, 255]));

        // Alpha that nobody filled in does not make the picture disappear.
        let without = [200, 100, 50, 0, 1, 2, 3, 0];
        assert_eq!(picture(&long(0xFF00_0000, &without)), expected([255, 255]));
    }

    #[test]
    fn a_png_inside_a_bitmap_is_the_png() {
        let mut dib = dib(40, [1, 1], 0, 5, b"\x89PNG and more");
        dib[20] = 4;
        assert_eq!(image_file(&dib).as_deref(), Some(&b"\x89PNG"[..]));
        dib[20] = 200;
        assert_eq!(image_file(&dib), None);
    }

    #[test]
    fn a_header_that_promises_more_than_there_is_is_refused() {
        let pixels = [0; 64];
        for size in [
            [i32::MAX, i32::MAX],
            [i32::MAX, i32::MIN],
            [65_535, 65_535],
            [-4, 4],
        ] {
            for bits in [1, 8, 16, 24, 32, u16::MAX] {
                assert_eq!(
                    image_file(&dib(40, size, bits, RGB, &pixels)),
                    None,
                    "{size:?} {bits}"
                );
            }
        }
        assert_eq!(image_file(&dib(40, [4, 5], 32, RGB, &pixels)), None);
        let mut colours = dib(40, [4, 4], 32, RGB, &pixels);
        assert!(image_file(&colours).is_some());
        colours[32..36].fill(0xFF);
        assert_eq!(image_file(&colours), None);
        assert_eq!(image_file(&[]), None);
        assert_eq!(image_file(&dib(40, [4, 4], 32, 1, &pixels)), None);
    }

    /// The same numbers every time, so that a failure can be looked into.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 24) as u32
        }

        fn pick<T: Copy>(&mut self, from: &[T]) -> T {
            from[self.roll() as usize % from.len()]
        }
    }

    #[test]
    fn no_block_of_bytes_breaks_the_reader() {
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
        for _ in 0..20_000 {
            let mut block: Vec<u8> = (0..dice.roll() % 400).map(|_| dice.roll() as u8).collect();
            let mut put = |at: usize, value: u32| {
                if let Some(field) = block.get_mut(at..at + 4) {
                    field.copy_from_slice(&value.to_le_bytes());
                }
            };
            put(
                0,
                dice.pick(&[0, 12, 39, 40, 52, 56, 108, 124, 300, u32::MAX]),
            );
            put(
                4,
                dice.pick(&[0, 1, 3, 9, 65_535, i32::MAX as u32, u32::MAX]),
            );
            put(
                8,
                dice.pick(&[0, 1, 3, 9, 65_535, i32::MIN as u32, u32::MAX]),
            );
            put(12, dice.pick(&[1, 4, 8, 16, 24, 32, 33, 65_535]) << 16 | 1);
            put(16, dice.pick(&[0, 1, 2, 3, 4, 5, 6, 99]));
            put(32, dice.pick(&[0, 1, 3, 256, 257, u32::MAX]));
            picture(&block);
        }
    }

    #[test]
    fn a_file_is_named_the_way_explorer_expects() {
        let block = file_list("C:\\a b\\ñ.mp4".encode_utf16());
        assert_eq!(block[..20], masks(&[20, 0, 0, 0, 1]));
        let names: Vec<u16> = block[20..]
            .as_chunks()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .collect();
        assert_eq!(String::from_utf16_lossy(&names), "C:\\a b\\ñ.mp4\0\0");
    }
}
