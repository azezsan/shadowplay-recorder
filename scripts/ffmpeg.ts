// Puts the pinned FFmpeg where the Rust build looks for it: `pnpm ffmpeg`.
// With `run`, it then runs a command that can find FFmpeg's libraries:
// `node scripts/ffmpeg.ts run cargo run -p recorder-app`.
//
// `.cargo/config.toml` points `FFMPEG_DIR` at `.ffmpeg` in the repo root.
// This script makes `.ffmpeg` a link to an FFmpeg with `include/`, `lib/`
// and `bin/`:
//
// - On Windows it downloads the pinned shared build into a cache folder
//   outside the repo, checks its SHA-256, and unpacks it. Every checkout
//   on the machine shares the one download.
// - On macOS it uses Homebrew's FFmpeg, installing it if it is missing.
//   Homebrew checks its own downloads; this script checks the version.
//
// It does nothing when `.ffmpeg` is already right, so `pnpm check` runs it
// every time. What the project relies on from FFmpeg is in docs/apis/ffmpeg.md.

import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readlinkSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import path from "node:path";
import process from "node:process";

/** The FFmpeg release line every platform must be on. */
export const FFMPEG_VERSION = "9.1";

/**
 * BtbN's shared GPL build for 64-bit Windows. The build is the last of its
 * month, which BtbN keeps for two years; daily builds are deleted after two
 * weeks. To raise it, see docs/apis/ffmpeg.md.
 */
export const WINDOWS_BUILD = {
  name: "ffmpeg-n9.1-7-gb19b76de55-win64-gpl-shared-9.1",
  url: "https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/ffmpeg-n9.1-7-gb19b76de55-win64-gpl-shared-9.1.zip",
  sha256: "65b78c3dd8e2885e1ac98f8ff39ae04fde4d88e9373fe30f24b87a4644ff3df4",
};

const link = path.join(import.meta.dirname, "..", ".ffmpeg");

/**
 * The environment with FFmpeg's `bin` folder first on the path. Windows
 * finds a program's DLLs there; nothing else needs it.
 */
export function withFfmpegOnPath(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  // Windows spells the variable `Path`; keep whichever is set.
  const key = Object.keys(env).find((name) => name.toUpperCase() === "PATH") ?? "PATH";
  return { ...env, [key]: [path.join(link, "bin"), env[key]].filter(Boolean).join(path.delimiter) };
}

/** Whether `ffmpeg -version` output is from the pinned release line. */
export function isPinnedVersion(versionOutput: string): boolean {
  const version = /^ffmpeg version n?(\d+\.\d+)/.exec(versionOutput)?.[1];
  return version === FFMPEG_VERSION;
}

function fail(message: string): never {
  console.error(`✗ ${message}`);
  process.exit(1);
}

function linkedTo(): string | undefined {
  try {
    return lstatSync(link).isSymbolicLink() ? readlinkSync(link) : undefined;
  } catch {
    return undefined;
  }
}

function pointLinkAt(folder: string): void {
  if (linkedTo() && path.resolve(linkedTo() ?? "") === path.resolve(folder)) return;
  rmSync(link, { recursive: true, force: true });
  // A junction needs no administrator rights on Windows.
  symlinkSync(folder, link, "junction");
  console.log(`.ffmpeg -> ${folder}`);
}

async function windowsFolder(): Promise<string> {
  const cache = path.join(
    process.env.LOCALAPPDATA ?? path.join(homedir(), ".cache"),
    "shadowplay-recorder",
    "ffmpeg",
  );
  const folder = path.join(cache, WINDOWS_BUILD.name);
  // Written last, so a folder with it was checked and fully unpacked.
  const done = path.join(folder, ".sha256");
  if (existsSync(done) && readFileSync(done, "utf8") === WINDOWS_BUILD.sha256) return folder;

  mkdirSync(cache, { recursive: true });
  console.log(`downloading ${WINDOWS_BUILD.url}`);
  const response = await fetch(WINDOWS_BUILD.url);
  if (!response.ok) fail(`the FFmpeg download answered ${response.status}`);
  const zip = Buffer.from(await response.arrayBuffer());
  const sha256 = createHash("sha256").update(zip).digest("hex");
  if (sha256 !== WINDOWS_BUILD.sha256) {
    fail(`the FFmpeg download has SHA-256 ${sha256}, expected ${WINDOWS_BUILD.sha256}`);
  }
  const zipPath = path.join(cache, `${WINDOWS_BUILD.name}.zip`);
  writeFileSync(zipPath, zip);
  rmSync(folder, { recursive: true, force: true });
  // Windows's own tar reads zip files. The zip holds one folder named after
  // the build. Unpack beside it and rename, so a half-unpacked folder is
  // never mistaken for a whole one.
  const unpacking = path.join(cache, "unpacking");
  rmSync(unpacking, { recursive: true, force: true });
  mkdirSync(unpacking);
  // By full path: Git's tar, first on the path in Git Bash, cannot read zips.
  const tar = path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe");
  execFileSync(tar, ["-xf", zipPath, "-C", unpacking], { stdio: "inherit" });
  renameSync(path.join(unpacking, WINDOWS_BUILD.name), folder);
  rmSync(unpacking, { recursive: true, force: true });
  rmSync(zipPath);
  writeFileSync(done, WINDOWS_BUILD.sha256);
  return folder;
}

function macFolder(): string {
  const brew = (args: string[]) => spawnSync("brew", args, { encoding: "utf8" });
  if (brew(["--version"]).status !== 0)
    fail("Homebrew is needed to set up FFmpeg: https://brew.sh");
  if (brew(["list", "--versions", "ffmpeg"]).status !== 0) {
    console.log("installing FFmpeg with Homebrew");
    if (spawnSync("brew", ["install", "ffmpeg"], { stdio: "inherit" }).status !== 0) {
      fail("brew install ffmpeg failed");
    }
  }
  // The `opt` folder stays put across Homebrew's own patch upgrades.
  const folder = brew(["--prefix", "ffmpeg"]).stdout.trim();
  const version = spawnSync(path.join(folder, "bin", "ffmpeg"), ["-version"], { encoding: "utf8" });
  if (version.status !== 0 || !isPinnedVersion(version.stdout)) {
    const found = version.stdout?.split("\n")[0] ?? "nothing";
    fail(
      `Homebrew's FFmpeg must be ${FFMPEG_VERSION}.x, found: ${found}. ` +
        "Run `brew upgrade ffmpeg`, or raise the pin as docs/apis/ffmpeg.md says.",
    );
  }
  return folder;
}

if (import.meta.main) {
  if (process.platform === "win32") pointLinkAt(await windowsFolder());
  else if (process.platform === "darwin") pointLinkAt(macFolder());
  else fail("FFmpeg setup is written for Windows and macOS only");

  const [mode, command, ...args] = process.argv.slice(2);
  if (mode === "run" && command) {
    const ran = spawnSync(command, args, { stdio: "inherit", env: withFfmpegOnPath(process.env) });
    process.exit(ran.status ?? 1);
  }
}
