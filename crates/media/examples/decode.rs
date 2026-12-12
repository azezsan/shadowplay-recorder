//! Measures decoding: `cargo run --release -p recorder-media --example decode -- <video> [--software]`.
//!
//! Decodes the whole file as the player would (pictures to BGRA, at most
//! 1920 wide) and prints which decoder was used and what a picture costs.

use std::path::PathBuf;
use std::time::Instant;

use recorder_media::{DecodeOptions, Decoded};

fn main() -> Result<(), recorder_media::Error> {
    let mut args = std::env::args().skip(1);
    let path = PathBuf::from(args.next().expect("usage: decode <video> [--software]"));
    let hardware = args.next().as_deref() != Some("--software");

    let media = recorder_media::open(&path)?;
    println!("{:?}", media.facts());
    let mut decoder = media.decoder(DecodeOptions {
        hardware,
        ..DecodeOptions::default()
    })?;
    let started = Instant::now();
    let (mut pictures, mut bytes) = (0u32, 0usize);
    while let Some(decoded) = decoder.next()? {
        if let Decoded::Picture(picture) = decoded {
            pictures += 1;
            bytes = picture.bgra.len();
        }
    }
    let took = started.elapsed();
    println!(
        "{pictures} pictures of {bytes} bytes in {took:.2?}: {:.2} ms each, {:.0} a second, decoded by {}",
        took.as_secs_f64() * 1000.0 / f64::from(pictures.max(1)),
        f64::from(pictures) / took.as_secs_f64(),
        decoder.accelerator().unwrap_or("the processor"),
    );
    Ok(())
}
