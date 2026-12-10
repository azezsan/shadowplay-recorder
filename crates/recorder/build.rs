//! Places the OBS runtime beside the recorder process's exe, so that the exe
//! finds `obs.dll` wherever Cargo built it. `src/obs_runtime.rs` says which
//! OBS build and which of its files.
//!
//! The build is downloaded once into a cache, checked against the pinned
//! checksum and unpacked there; each build profile then gets a copy of the
//! files that ship. Nothing is fetched for a target other than Windows. A
//! Windows build on another OS skips the step too, unless
//! `OBS_RUNTIME_STAGE` is set: the exe would not run there anyway.
//!
//! The cache is `OBS_RUNTIME_CACHE`, or `obs-runtime` in Cargo's target
//! folder. The download and the unpacking use `curl` and `tar`, which
//! Windows 10 and later ship in `System32`.

#[path = "src/obs_runtime.rs"]
#[allow(dead_code)]
mod obs_runtime;

use std::env;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/obs_runtime.rs");
    println!("cargo:rerun-if-env-changed=OBS_RUNTIME_CACHE");
    println!("cargo:rerun-if-env-changed=OBS_RUNTIME_STAGE");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if !cfg!(windows) && env::var_os("OBS_RUNTIME_STAGE").is_none() {
        println!(
            "cargo:warning=not placing the OBS runtime: this is a Windows build on another OS"
        );
        return;
    }
    if let Err(e) = stage() {
        panic!(
            "could not place the OBS runtime {}: {e}",
            obs_runtime::VERSION
        );
    }
}

fn stage() -> Result<(), String> {
    let profile = profile_folder()?;
    let cache = match env::var_os("OBS_RUNTIME_CACHE") {
        Some(cache) => PathBuf::from(cache),
        None => profile
            .parent()
            .ok_or("the profile folder has no parent")?
            .join("obs-runtime"),
    };
    // A build cache may bring this script's result back without the files
    // it placed. Naming one makes Cargo run the script again when it is
    // missing.
    println!(
        "cargo:rerun-if-changed={}",
        profile.join("obs.dll").display()
    );
    let unpacked = unpacked(&cache)?;
    let mut placed = 0;
    let mut ships = Vec::new();
    for file in files_under(&unpacked).map_err(|e| format!("could not list the OBS build: {e}"))? {
        let inside = file
            .strip_prefix(&unpacked)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .replace('\\', "/");
        let Some(place) = obs_runtime::placement(&inside) else {
            continue;
        };
        let target = profile.join(&place);
        ships.push(place);
        let same =
            |a: &Path, b: &Path| Some(fs::metadata(a).ok()?.len() == fs::metadata(b).ok()?.len());
        if same(&file, &target) == Some(true) {
            continue;
        }
        let copy = || {
            fs::create_dir_all(target.parent().expect("a file has a folder"))?;
            fs::copy(&file, &target)
        };
        copy().map_err(|e| format!("could not place {}: {e}", target.display()))?;
        placed += 1;
    }
    // What was placed, for whoever packs the app: one path a line.
    ships.sort();
    let list = profile.join(obs_runtime::PLACED_LIST);
    fs::write(&list, ships.join("\n") + "\n")
        .map_err(|e| format!("could not write {}: {e}", list.display()))?;
    if placed > 0 {
        println!(
            "cargo:warning=placed {placed} files of OBS {} in {}",
            obs_runtime::VERSION,
            profile.display()
        );
    }
    Ok(())
}

/// The folder Cargo puts this profile's exes in, such as `target/debug`:
/// the parent of the `build` folder that holds every build script's output.
fn profile_folder() -> Result<PathBuf, String> {
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?);
    out.ancestors()
        .find(|folder| folder.file_name().is_some_and(|name| name == "build"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("{} is not inside a build folder", out.display()))
}

/// The pinned OBS build, unpacked in the cache. Downloads, checks and
/// unpacks it the first time.
fn unpacked(cache: &Path) -> Result<PathBuf, String> {
    let folder = cache.join(obs_runtime::VERSION);
    // Written last, and names the checksum, so a half-unpacked folder or
    // one from another pin is never taken for a good one.
    let done = folder.join(".unpacked");
    if fs::read_to_string(&done).is_ok_and(|sum| sum.trim() == obs_runtime::SHA256) {
        return Ok(folder);
    }
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).map_err(|e| format!("could not make {}: {e}", folder.display()))?;

    let archive = cache.join(format!("obs-{}.zip", obs_runtime::VERSION));
    if sha256(&archive).ok().as_deref() != Some(obs_runtime::SHA256) {
        run(Command::new(system_tool("curl"))
            .args([
                "--fail",
                "--location",
                "--silent",
                "--show-error",
                "--output",
            ])
            .arg(&archive)
            .arg(obs_runtime::URL))?;
        let sum = sha256(&archive).map_err(|e| format!("could not read the download: {e}"))?;
        if sum != obs_runtime::SHA256 {
            let _ = fs::remove_file(&archive);
            return Err(format!(
                "the download's SHA-256 is {sum}, not the pinned {}",
                obs_runtime::SHA256
            ));
        }
    }
    run(Command::new(system_tool("tar"))
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(&folder))?;
    fs::write(&done, obs_runtime::SHA256).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&archive);
    Ok(folder)
}

/// Windows's own copy of a tool. A shell's `tar` earlier on the path, such
/// as Git's, cannot unpack a zip.
fn system_tool(name: &str) -> PathBuf {
    match env::var_os("SystemRoot") {
        Some(root) if cfg!(windows) => PathBuf::from(root)
            .join("System32")
            .join(format!("{name}.exe")),
        _ => PathBuf::from(name),
    }
}

fn run(command: &mut Command) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|e| format!("could not run {command:?}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{command:?} ended with {status}"))
    }
}

fn sha256(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        match file.read(&mut buffer)? {
            0 => break,
            read => hasher.update(&buffer[..read]),
        }
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn files_under(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            } else {
                files.push(entry.path());
            }
        }
    }
    Ok(files)
}
