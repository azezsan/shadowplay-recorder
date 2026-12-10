import assert from "node:assert/strict";
import { test } from "node:test";
import { hiddenFromTheTauriApp, missingAppAssets } from "./app-release.ts";

const complete = [
  "azezsan.recorder-app-1.2.3-delta.nupkg",
  "azezsan.recorder-app-1.2.3-full.nupkg",
  "azezsan.recorder-app-win-Portable.zip",
  "azezsan.recorder-app-win-Setup.exe",
  "releases.win.json",
];

test("a complete release of the new app is missing nothing", () => {
  assert.deepEqual(missingAppAssets(complete, "1.2.3"), []);
});

test("the first release has no small update package and is still complete", () => {
  const first = complete.filter((name) => !name.endsWith("-delta.nupkg"));
  assert.deepEqual(missingAppAssets(first, "1.2.3"), []);
});

test("an empty release is missing the Setup, the update package and the feed", () => {
  assert.equal(missingAppAssets([], "1.2.3").length, 3);
});

test("the update package of another version does not count", () => {
  const stale = complete.map((name) => name.replace("1.2.3-full", "1.2.2-full"));
  assert.deepEqual(missingAppAssets(stale, "1.2.3"), ["the update package (*-1.2.3-full.nupkg)"]);
});

test("a pre-release that is not the latest release is hidden from the Tauri app", () => {
  const release = { tag: "app-v1.2.3", isPrerelease: true, isDraft: false, assets: complete };
  assert.deepEqual(hiddenFromTheTauriApp(release, "v0.1.1"), []);
});

test("a full release would be offered to the Tauri app's updater", () => {
  const release = { tag: "app-v1.2.3", isPrerelease: false, isDraft: false, assets: complete };
  assert.deepEqual(hiddenFromTheTauriApp(release, "app-v1.2.3"), [
    "it is not a pre-release",
    "it is the repository's latest release",
  ]);
});

test("a release carrying the Tauri updater's file is refused", () => {
  const release = {
    tag: "app-v1.2.3",
    isPrerelease: true,
    isDraft: false,
    assets: [...complete, "latest.json"],
  };
  assert.deepEqual(hiddenFromTheTauriApp(release, "v0.1.1"), [
    "it carries latest.json, the Tauri updater's file",
  ]);
});

test("a draft is not published, so the new app cannot see it either", () => {
  const release = { tag: "app-v1.2.3", isPrerelease: true, isDraft: true, assets: complete };
  assert.deepEqual(hiddenFromTheTauriApp(release, "v0.1.1"), ["it is still a draft"]);
});
