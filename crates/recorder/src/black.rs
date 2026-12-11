//! Telling a black picture from a real one by sampling pixels. A capture
//! that fails usually fails silently: OBS says it runs and every frame is
//! black. So the recorder looks at what it records.
//!
//! A look is a small grid of brightness values taken from one frame.
//! `choice` decides when to look and what a run of black looks means.

/// The grid a frame is sampled on.
pub const COLUMNS: usize = 64;
pub const ROWS: usize = 36;

/// A pixel is lit when its brightness is above this. Video black is 16 on
/// the 0 to 255 scale OBS records in; the rest is room for noise and for a
/// dark grey that is still nothing to see.
pub const LIT_ABOVE: u8 = 32;

/// A look is black when fewer than this many of every thousand pixels are
/// lit: 0.5%. A cursor on a black screen is still a black screen.
pub const LIT_PER_THOUSAND: usize = 5;

/// True if `sample` shows nothing. An empty sample is black: no frame came.
pub fn is_black(sample: &[u8]) -> bool {
    let lit = sample.iter().filter(|&&pixel| pixel > LIT_ABOVE).count();
    sample.is_empty() || lit * 1000 < sample.len() * LIT_PER_THOUSAND
}

/// A [`COLUMNS`] by [`ROWS`] grid of brightness values from a frame's
/// brightness plane: `height` rows of `stride` bytes, of which the first
/// `width` are pixels. Each value is the pixel at the middle of its cell.
/// `None` if the plane is smaller than it says or than the grid.
pub fn sample(plane: &[u8], stride: usize, width: usize, height: usize) -> Option<Vec<u8>> {
    if width < COLUMNS || height < ROWS || stride < width {
        return None;
    }
    if plane.len() < stride * (height - 1) + width {
        return None;
    }
    let mut grid = Vec::with_capacity(COLUMNS * ROWS);
    for row in 0..ROWS {
        let y = (row * 2 + 1) * height / (ROWS * 2);
        for column in 0..COLUMNS {
            let x = (column * 2 + 1) * width / (COLUMNS * 2);
            grid.push(plane[y * stride + x]);
        }
    }
    Some(grid)
}

// HDR recordings (#88).

/// [`sample`] for a ten-bit frame, as HDR ones are: each pixel is two
/// bytes, low byte first, with its ten bits at the top of the pair. The
/// values are the top eight of the ten, so video black is 16 here too and
/// [`is_black`] reads both kinds alike. `stride` is in bytes.
pub fn sample_ten_bit(plane: &[u8], stride: usize, width: usize, height: usize) -> Option<Vec<u8>> {
    if width < COLUMNS || height < ROWS || stride < width * 2 {
        return None;
    }
    if plane.len() < stride * (height - 1) + width * 2 {
        return None;
    }
    let mut grid = Vec::with_capacity(COLUMNS * ROWS);
    for row in 0..ROWS {
        let y = (row * 2 + 1) * height / (ROWS * 2);
        for column in 0..COLUMNS {
            let x = (column * 2 + 1) * width / (COLUMNS * 2);
            // The high byte of the pair.
            grid.push(plane[y * stride + x * 2 + 1]);
        }
    }
    Some(grid)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid's worth of black with `lit` bright pixels in it.
    fn grid_with(lit: usize) -> Vec<u8> {
        let mut grid = vec![16u8; COLUMNS * ROWS];
        grid[..lit].fill(200);
        grid
    }

    #[test]
    fn a_picture_is_black_until_half_a_percent_of_it_is_lit() {
        // 2304 pixels: 0.5% is 11.52, so 11 lit pixels are still black.
        for (lit, black) in [(0, true), (11, true), (12, false), (2304, false)] {
            assert_eq!(is_black(&grid_with(lit)), black, "{lit} lit pixels");
        }
    }

    #[test]
    fn dark_grey_and_noise_are_not_lit() {
        assert!(is_black(&vec![LIT_ABOVE; COLUMNS * ROWS]));
        assert!(!is_black(&vec![LIT_ABOVE + 1; COLUMNS * ROWS]));
    }

    #[test]
    fn no_frame_is_black() {
        assert!(is_black(&[]));
    }

    #[test]
    fn a_frame_is_sampled_at_the_middle_of_each_cell() {
        // 1920×1080 with padding at the end of each row. One cell is 30×30
        // pixels, so the first value is the pixel at (15, 15).
        let (stride, width, height) = (1984, 1920, 1080);
        let mut plane = vec![16u8; stride * height];
        plane[15 * stride + 15] = 200;
        plane[(1080 - 15) * stride + (1920 - 15)] = 210;
        // Padding is never read.
        plane[15 * stride + 1950] = 255;

        let grid = sample(&plane, stride, width, height).unwrap();

        assert_eq!(grid.len(), COLUMNS * ROWS);
        assert_eq!(grid[0], 200);
        assert_eq!(grid[COLUMNS * ROWS - 1], 210);
        assert_eq!(grid.iter().filter(|&&pixel| pixel > 16).count(), 2);
    }

    #[test]
    fn a_plane_shorter_than_it_says_is_not_read() {
        assert_eq!(sample(&[0; 100], 1920, 1920, 1080), None);
        assert_eq!(sample(&[0; 100], 10, 10, 10), None);
        assert_eq!(sample(&vec![0; 64 * 36], 32, 64, 36), None);
    }

    // HDR recordings (#88).

    /// A ten-bit brightness plane: two bytes a pixel, the ten bits at the
    /// top of the pair, low byte first.
    fn ten_bit_plane(stride: usize, height: usize, value: u16) -> Vec<u8> {
        let pair = (value << 6).to_le_bytes();
        (0..stride * height).map(|at| pair[at % 2]).collect()
    }

    fn set_ten_bit(plane: &mut [u8], stride: usize, x: usize, y: usize, value: u16) {
        let at = y * stride + x * 2;
        plane[at..at + 2].copy_from_slice(&(value << 6).to_le_bytes());
    }

    #[test]
    fn a_ten_bit_frame_is_sampled_on_the_same_scale_as_an_eight_bit_one() {
        // 1920×1080, two bytes a pixel, with padding. Video black is 64 of
        // 1023, which is 16 of 255.
        let (stride, width, height) = (3968, 1920, 1080);
        let mut plane = ten_bit_plane(stride, height, 64);
        set_ten_bit(&mut plane, stride, 15, 15, 800);
        set_ten_bit(&mut plane, stride, 1920 - 15, 1080 - 15, 1023);

        let grid = sample_ten_bit(&plane, stride, width, height).unwrap();

        assert_eq!(grid.len(), COLUMNS * ROWS);
        assert_eq!(grid[0], 200);
        assert_eq!(grid[COLUMNS * ROWS - 1], 255);
        assert_eq!(grid.iter().filter(|&&pixel| pixel != 16).count(), 2);
        assert!(is_black(&grid));
    }

    #[test]
    fn a_ten_bit_plane_shorter_than_it_says_is_not_read() {
        assert_eq!(sample_ten_bit(&[0; 100], 3840, 1920, 1080), None);
        // A stride that only fits one byte a pixel.
        assert_eq!(
            sample_ten_bit(&vec![0; 1920 * 1080], 1920, 1920, 1080),
            None
        );
    }
}
