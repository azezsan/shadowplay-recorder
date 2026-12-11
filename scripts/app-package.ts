// Packs the new app (crates/app) into its Setup and update packages, and
// publishes them. The release workflow runs both steps; CI runs the first.
//
//   node scripts/app-package.ts pack [--no-ffmpeg] [--no-previous]
//   node scripts/app-package.ts publish <tag>
//   node scripts/app-package.ts vpk-version
//
// `pack` expects `cargo build --release -p recorder-app -p recorder-process`
// to have run and
// Velopack's packer `vpk` to be installed. It leaves everything under
// `<target>/app-package/`. What is relied on from Velopack, and why a release
// is published the way it is, is in docs/apis/velopack.md.

import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";
import { checkAppReleaseTag, latestAppTag } from "./app-release-tag.ts";
import { workspaceVersion } from "./release-tag.ts";

/**
 * What the installed app is to Windows. The id names its folder in
 * `%LocalAppData%` and must never change once a release is out: a copy
 * installed under another id is a different app and gets no update. It must
 * also differ from the app's data folder (`DATA_FOLDER` in
 * crates/app/src/main.rs), which uninstalling must not remove. Both the id
 * and the title are placeholders until the app has a name (#23).
 */
export const PACKAGE = {
  id: "azezsan.recorder-app",
  title: "Recorder (new app)",
  authors: "azezsan",
  mainExe: "recorder-app.exe",
  // Velopack's default for Windows. The installed app looks for
  // `releases.<channel>.json`, so this never changes either.
  channel: "win",
} as const;

/** The file the installed app reads to learn which packages exist. */
const RELEASE_FEED = `releases.${PACKAGE.channel}.json`;

/**
 * The folder FFmpeg's libraries are taken from: `bin` inside `FFMPEG_DIR`,
 * the variable the FFmpeg bindings are built against and where the pinned
 * FFmpeg build keeps its DLLs. This is the one place that decides it.
 */
export function ffmpegLibraries(env: NodeJS.ProcessEnv): string | undefined {
  return env.FFMPEG_DIR ? join(env.FFMPEG_DIR, "bin") : undefined;
}

/** What FFmpeg's licence is called in the package, beside the app's own. */
const FFMPEG_LICENCE = "LICENSE-FFmpeg.txt";

/** The recorder process's exe, which the app starts from its own folder. */
const RECORDER_EXE = "recorder-process.exe";
/**
 * The list the recorder process's build script writes beside its exe: every
 * file of the OBS runtime it placed there, one path a line
 * (`PLACED_LIST` in crates/recorder/src/obs_runtime.rs).
 */
const OBS_RUNTIME_LIST = "obs-runtime.txt";

/**
 * Fills the folder `into` with exactly what is installed: the app, the
 * licence, the notices, every library in the folder `ffmpeg` beside the
 * app, where Windows looks for them, with the FFmpeg build's licence, and from the folder `recorder` the
 * recorder process with the OBS runtime, laid out as it was built. Returns
 * the file names.
 */
export function stage(from: {
  repo: string;
  exe: string;
  ffmpeg: string | undefined;
  recorder: string;
  into: string;
}): string[] {
  if (!existsSync(from.exe)) {
    throw new Error(`${from.exe} does not exist; build ${PACKAGE.mainExe} for release first`);
  }
  const files: [name: string, source: string][] = [
    [PACKAGE.mainExe, from.exe],
    ["LICENSE", join(from.repo, "LICENSE")],
    ["THIRD-PARTY-NOTICES.md", join(from.repo, "THIRD-PARTY-NOTICES.md")],
  ];
  if (from.ffmpeg !== undefined) {
    const libraries = existsSync(from.ffmpeg)
      ? readdirSync(from.ffmpeg).filter((name) => name.toLowerCase().endsWith(".dll"))
      : [];
    if (!libraries.length) throw new Error(`no FFmpeg libraries (*.dll) in ${from.ffmpeg}`);
    for (const name of libraries) files.push([name, join(from.ffmpeg, name)]);
    // The build's licence, which must ship with its libraries
    // (docs/apis/ffmpeg.md), sits beside the bin folder.
    const licence = join(from.ffmpeg, "..", "LICENSE.txt");
    if (!existsSync(licence)) throw new Error(`FFmpeg's ${licence} does not exist`);
    files.push([FFMPEG_LICENCE, licence]);
  }
  const list = join(from.recorder, OBS_RUNTIME_LIST);
  if (!existsSync(join(from.recorder, RECORDER_EXE)) || !existsSync(list)) {
    throw new Error(
      `${from.recorder} has no ${RECORDER_EXE} with its ${OBS_RUNTIME_LIST}; build recorder-process for release first`,
    );
  }
  const runtime = readFileSync(list, "utf8").split("\n").filter(Boolean);
  if (!runtime.length) throw new Error(`${list} lists no file of the OBS runtime`);
  for (const name of [RECORDER_EXE, ...runtime]) files.push([name, join(from.recorder, name)]);
  rmSync(from.into, { recursive: true, force: true });
  for (const [name, source] of files) {
    mkdirSync(join(from.into, name, ".."), { recursive: true });
    copyFileSync(source, join(from.into, name));
  }
  return files.map(([name]) => name);
}

/** The packer's version: that of the `velopack` crate, which the app pins exactly. */
export function vpkVersion(appCargoToml: string): string {
  const version = /^velopack\s*=\s*"=([^"]+)"/m.exec(appCargoToml)?.[1];
  if (!version) throw new Error("crates/app/Cargo.toml does not pin velopack to an exact version");
  return version;
}

/** The arguments for `vpk`: pack the folder `files` as `version` into the folder `releases`. */
export function vpkPackArgs(version: string, files: string, releases: string): string[] {
  return [
    "pack",
    ...["--packId", PACKAGE.id],
    ...["--packVersion", version],
    ...["--packDir", files],
    ...["--mainExe", PACKAGE.mainExe],
    ...["--packTitle", PACKAGE.title],
    ...["--packAuthors", PACKAGE.authors],
    ...["--channel", PACKAGE.channel],
    // Without it the packer assumes a 32-bit app.
    ...["--runtime", "win-x64"],
    ...["--outputDir", releases],
  ];
}

/**
 * Which of the files in the packer's output folder go on the release: all it
 * made, less the files of the previous release that were put there to make
 * the small update package from, and less two files nothing reads.
 */
export function assetsToPublish(packed: string[], previous: string[]): string[] {
  const unread = ["RELEASES", `assets.${PACKAGE.channel}.json`];
  return packed
    .filter((name) => name === RELEASE_FEED || !previous.includes(name))
    .filter((name) => !unread.includes(name))
    .sort();
}

function fail(message: string): never {
  console.error(`✗ ${message}`);
  process.exit(1);
}

function run(command: string, ...args: string[]): void {
  console.log(`$ ${command} ${args.join(" ")}`);
  const result = spawnSync(command, args, { stdio: "inherit" });
  if (result.error) fail(`could not run ${command}: ${result.error.message}`);
  if (result.status !== 0) process.exit(result.status ?? 1);
}

function read(command: string, ...args: string[]): string {
  return execFileSync(command, args, { encoding: "utf8" }).trim();
}

/** Puts the previous release's full package into `previous`, if there is a previous release. */
function downloadPrevious(previous: string): void {
  const tags = read(
    "gh",
    "release",
    "list",
    "--limit",
    "200",
    "--json",
    "tagName",
    "--jq",
    ".[].tagName",
  );
  const tag = latestAppTag(tags.split("\n"));
  if (!tag) {
    console.log("no earlier release of the new app: this one has no small update package");
    return;
  }
  run(
    "gh",
    "release",
    "download",
    tag,
    "--dir",
    previous,
    "--pattern",
    "*-full.nupkg",
    "--pattern",
    RELEASE_FEED,
  );
}

if (import.meta.main) {
  const repo = fileURLToPath(new URL("..", import.meta.url));
  const target = process.env.CARGO_TARGET_DIR ?? join(repo, "target");
  const out = join(target, "app-package");
  const files = join(out, "files");
  const previous = join(out, "previous");
  const releases = join(out, "releases");
  const [command, ...args] = process.argv.slice(2);
  const cargoToml = readFileSync(join(repo, "Cargo.toml"), "utf8");

  if (command === "vpk-version") {
    console.log(vpkVersion(readFileSync(join(repo, "crates/app/Cargo.toml"), "utf8")));
  } else if (command === "pack") {
    const version = workspaceVersion(cargoToml);
    if (!version) fail("Cargo.toml has no version in [workspace.package]");
    const ffmpeg = args.includes("--no-ffmpeg") ? undefined : ffmpegLibraries(process.env);
    if (!ffmpeg && !args.includes("--no-ffmpeg")) {
      fail("FFMPEG_DIR is not set, so FFmpeg's libraries cannot be packed");
    }
    rmSync(out, { recursive: true, force: true });
    let staged: string[];
    try {
      const built = join(target, "release");
      staged = stage({
        repo,
        exe: join(built, PACKAGE.mainExe),
        ffmpeg,
        recorder: built,
        into: files,
      });
    } catch (e) {
      fail(e instanceof Error ? e.message : String(e));
    }
    console.log(`staged ${staged.length} files`);
    mkdirSync(previous, { recursive: true });
    mkdirSync(releases, { recursive: true });
    if (!args.includes("--no-previous")) downloadPrevious(previous);
    for (const name of readdirSync(previous))
      copyFileSync(join(previous, name), join(releases, name));
    run("vpk", ...vpkPackArgs(version, files, releases));
    console.log(
      `✓ packed ${assetsToPublish(readdirSync(releases), readdirSync(previous)).join(", ")}`,
    );
  } else if (command === "publish") {
    const tag = args[0] ?? fail("usage: node scripts/app-package.ts publish <tag>");
    const check = checkAppReleaseTag(tag, cargoToml);
    if (!check.ok) fail(check.error);
    const assets = assetsToPublish(readdirSync(releases), readdirSync(previous));
    // A pre-release, always: the Tauri app's updater reads the latest full
    // release, and must never be handed this one.
    run(
      "gh",
      ...["release", "create", tag, "--verify-tag", "--prerelease", "--latest=false"],
      ...["--title", `${PACKAGE.title} ${check.version}`, "--generate-notes"],
      ...assets.map((name) => join(releases, name)),
    );
  } else {
    fail(
      "usage: node scripts/app-package.ts pack [--no-ffmpeg] [--no-previous] | publish <tag> | vpk-version",
    );
  }
}
