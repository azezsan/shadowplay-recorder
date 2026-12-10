import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { assetsToPublish, ffmpegLibraries, stage, vpkPackArgs, vpkVersion } from "./app-package.ts";

/** A folder holding `files`, each with its own name as content. */
function folder(...files: string[]): string {
  const dir = mkdtempSync(join(tmpdir(), "app-package-"));
  for (const file of files) {
    mkdirSync(join(dir, file, ".."), { recursive: true });
    writeFileSync(join(dir, file), file);
  }
  return dir;
}

function build() {
  return {
    repo: folder("THIRD-PARTY-NOTICES.md", "LICENSE"),
    exe: join(folder("recorder-app.exe"), "recorder-app.exe"),
    into: join(folder(), "files"),
  };
}

test("the package holds the app, the licence, the notices and FFmpeg's libraries", () => {
  const ffmpeg = folder("bin/avcodec-62.dll", "bin/avutil-60.dll", "bin/ffmpeg.exe", "lib/a.lib");
  const paths = build();

  stage({ ...paths, ffmpeg: join(ffmpeg, "bin") });

  assert.deepEqual(readdirSync(paths.into).sort(), [
    "LICENSE",
    "THIRD-PARTY-NOTICES.md",
    "avcodec-62.dll",
    "avutil-60.dll",
    "recorder-app.exe",
  ]);
  assert.equal(readFileSync(join(paths.into, "avutil-60.dll"), "utf8"), "bin/avutil-60.dll");
});

test("a package is rebuilt from nothing, so no file of an older build ships", () => {
  const paths = build();
  mkdirSync(paths.into);
  writeFileSync(join(paths.into, "left-over.dll"), "old");

  stage({ ...paths, ffmpeg: undefined });

  assert.deepEqual(readdirSync(paths.into).sort(), [
    "LICENSE",
    "THIRD-PARTY-NOTICES.md",
    "recorder-app.exe",
  ]);
});

test("a folder with no FFmpeg library in it is refused", () => {
  const ffmpeg = folder("bin/readme.txt");
  assert.throws(() => stage({ ...build(), ffmpeg: join(ffmpeg, "bin") }), /no FFmpeg libraries/);
});

test("an app that was not built is refused", () => {
  const paths = { ...build(), exe: join(folder(), "recorder-app.exe") };
  assert.throws(() => stage({ ...paths, ffmpeg: undefined }), /recorder-app\.exe/);
});

test("FFmpeg's libraries come from the bin folder of FFMPEG_DIR", () => {
  assert.equal(ffmpegLibraries({ FFMPEG_DIR: "C:\\ffmpeg" }), join("C:\\ffmpeg", "bin"));
  assert.equal(ffmpegLibraries({}), undefined);
});

test("the packer is the version of the velopack crate the app is built with", () => {
  assert.equal(vpkVersion('[dependencies]\nlog = "0.4"\nvelopack = "=1.2.161"\n'), "1.2.161");
  assert.throws(() => vpkVersion('velopack = "1.2"\n'), /exact version/);
});

test("the packer is told the version, the staged files and the main exe", () => {
  const args = vpkPackArgs("1.2.3", "out/files", "out/releases");
  const value = (flag: string) => args[args.indexOf(flag) + 1];
  assert.equal(args[0], "pack");
  assert.equal(value("--packVersion"), "1.2.3");
  assert.equal(value("--packDir"), "out/files");
  assert.equal(value("--outputDir"), "out/releases");
  assert.equal(value("--mainExe"), "recorder-app.exe");
  assert.equal(value("--channel"), "win");
  assert.equal(value("--runtime"), "win-x64");
});

test("a release carries what the packer made, not the older release it was compared with", () => {
  const packed = [
    "RELEASES",
    "assets.win.json",
    "releases.win.json",
    "app-1.2.2-full.nupkg",
    "app-1.2.3-delta.nupkg",
    "app-1.2.3-full.nupkg",
    "app-win-Portable.zip",
    "app-win-Setup.exe",
  ];
  assert.deepEqual(assetsToPublish(packed, ["app-1.2.2-full.nupkg", "releases.win.json"]), [
    "app-1.2.3-delta.nupkg",
    "app-1.2.3-full.nupkg",
    "app-win-Portable.zip",
    "app-win-Setup.exe",
    "releases.win.json",
  ]);
});
