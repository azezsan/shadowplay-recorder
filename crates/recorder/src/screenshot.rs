//! A screenshot: one still of the picture, written as a PNG.
//!
//! The file is written under a temporary name beside its own and given its
//! name only once it is whole, so nothing ever shows half a picture: the
//! library does not list the temporary name. A file that already has the
//! name is never replaced.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

/// One still picture: `width` × `height` pixels, top row first, three bytes
/// a pixel (red, green, blue).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl Picture {
    /// A picture from rows of four bytes a pixel (red, green, blue and one
    /// more that is dropped), each row `stride` bytes long, as a graphics
    /// card hands them over. `None` when `rows` is too short for that.
    pub fn from_rgbx(rows: &[u8], stride: usize, width: u32, height: u32) -> Option<Self> {
        let (wide, high) = (width as usize, height as usize);
        if wide == 0
            || high == 0
            || stride < wide * 4
            || rows.len() < stride * (high - 1) + wide * 4
        {
            return None;
        }
        let mut rgb = Vec::with_capacity(wide * high * 3);
        for row in rows.chunks(stride).take(high) {
            for [red, green, blue, _] in row[..wide * 4].as_chunks::<4>().0 {
                rgb.extend_from_slice(&[*red, *green, *blue]);
            }
        }
        Some(Self { width, height, rgb })
    }
}

/// The name `file` is written under until it is whole.
pub fn temporary_name(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

/// Writes `picture` to `file` as a PNG. On failure nothing is left behind,
/// and the error is a sentence for the activity.
pub fn save(picture: &Picture, file: &Path) -> Result<(), String> {
    let pixels = picture.width as usize * picture.height as usize;
    if pixels == 0 || picture.rgb.len() != pixels * 3 {
        return Err("the picture is empty".into());
    }
    if file.exists() {
        return Err(format!("{} exists already", file.display()));
    }
    let part = temporary_name(file);
    let written = write(picture, &part).and_then(|()| {
        // A hard link fails when the name is taken, so a file that appeared
        // meanwhile is not replaced either. A file system without hard
        // links gets a rename.
        fs::hard_link(&part, file)
            .and_then(|()| fs::remove_file(&part))
            .or_else(|_| match file.exists() {
                true => Err(format!("{} exists already", file.display())),
                false => fs::rename(&part, file).map_err(|e| e.to_string()),
            })
    });
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written.map_err(|e| format!("the screenshot could not be written: {e}"))
}

fn write(picture: &Picture, file: &Path) -> Result<(), String> {
    let explain = |e: &dyn std::fmt::Display| e.to_string();
    let out = File::create(file).map_err(|e| explain(&e))?;
    let mut encoder = png::Encoder::new(BufWriter::new(out), picture.width, picture.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    // A press should be answered at once; the file is a little larger.
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|e| explain(&e))?;
    writer
        .write_image_data(&picture.rgb)
        .map_err(|e| explain(&e))?;
    writer.finish().map_err(|e| explain(&e))
}

/// Reads a PNG that [`save`] wrote back into a picture.
pub fn read(file: &Path) -> Result<Picture, String> {
    let explain = |e: &dyn std::fmt::Display| e.to_string();
    let input = std::io::BufReader::new(File::open(file).map_err(|e| explain(&e))?);
    let mut reader = png::Decoder::new(input)
        .read_info()
        .map_err(|e| explain(&e))?;
    let size = reader
        .output_buffer_size()
        .ok_or("the picture is too large")?;
    let mut rgb = vec![0; size];
    let info = reader.next_frame(&mut rgb).map_err(|e| explain(&e))?;
    if info.color_type != png::ColorType::Rgb || info.bit_depth != png::BitDepth::Eight {
        return Err("not a screenshot of this app".into());
    }
    rgb.truncate(info.buffer_size());
    Ok(Picture {
        width: info.width,
        height: info.height,
        rgb,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_drops_the_fourth_byte_and_the_padding_of_each_row() {
        // Two pixels a row, rows padded to twelve bytes.
        let rows = [
            1, 2, 3, 255, 4, 5, 6, 0, 99, 99, 99, 99, //
            7, 8, 9, 255, 10, 11, 12, 7,
        ];

        let picture = Picture::from_rgbx(&rows, 12, 2, 2).unwrap();

        assert_eq!(picture.rgb, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        assert_eq!((picture.width, picture.height), (2, 2));
    }

    #[test]
    fn rows_too_short_for_the_size_are_no_picture() {
        assert_eq!(Picture::from_rgbx(&[0; 15], 8, 2, 2), None);
        assert_eq!(Picture::from_rgbx(&[0; 16], 4, 2, 2), None);
        assert_eq!(Picture::from_rgbx(&[], 0, 0, 0), None);
    }

    #[test]
    fn a_picture_of_the_wrong_length_is_not_written() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("shot.png");
        let picture = Picture {
            width: 2,
            height: 2,
            rgb: vec![0; 5],
        };

        assert!(save(&picture, &file).is_err());
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_folder_that_is_not_there_fails_in_words() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("gone").join("shot.png");
        let picture = Picture {
            width: 1,
            height: 1,
            rgb: vec![0; 3],
        };

        let failed = save(&picture, &file).unwrap_err();

        assert!(failed.starts_with("the screenshot could not be written: "));
    }
}
