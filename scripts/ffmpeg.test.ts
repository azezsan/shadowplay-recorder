import assert from "node:assert/strict";
import path from "node:path";
import { test } from "node:test";
import { isPinnedVersion, withFfmpegOnPath, WINDOWS_BUILD } from "./ffmpeg.ts";

test("an FFmpeg of the pinned release line is accepted, with or without a patch number", () => {
  assert.ok(isPinnedVersion("ffmpeg version 9.1 Copyright (c) 2000-2026 the FFmpeg developers"));
  assert.ok(isPinnedVersion("ffmpeg version 9.1.2 Copyright (c) 2000-2026"));
  assert.ok(isPinnedVersion("ffmpeg version n9.1-7-gb19b76de55-20261130 Copyright (c)"));
});

test("an FFmpeg of another release line is refused", () => {
  assert.ok(!isPinnedVersion("ffmpeg version 9.0.2 Copyright (c) 2000-2026"));
  assert.ok(!isPinnedVersion("ffmpeg version 9.10 Copyright (c) 2000-2026"));
  assert.ok(!isPinnedVersion("ffmpeg version N-121000-gabcdef Copyright (c)"));
  assert.ok(!isPinnedVersion(""));
});

test("the Windows build is pinned to one file and its checksum", () => {
  assert.match(WINDOWS_BUILD.url, /\/autobuild-\d{4}-\d{2}-\d{2}-\d{2}-\d{2}\//);
  assert.ok(WINDOWS_BUILD.url.endsWith(`/${WINDOWS_BUILD.name}.zip`));
  assert.match(WINDOWS_BUILD.sha256, /^[0-9a-f]{64}$/);
});

test("FFmpeg's programs come first on the path, whatever the variable is called", () => {
  const bin = path.join(import.meta.dirname, "..", ".ffmpeg", "bin");
  assert.equal(
    withFfmpegOnPath({ Path: "C:\\Windows" }).Path,
    `${bin}${path.delimiter}C:\\Windows`,
  );
  assert.equal(withFfmpegOnPath({}).PATH, bin);
});
