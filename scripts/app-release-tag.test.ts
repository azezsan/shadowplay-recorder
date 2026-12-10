import assert from "node:assert/strict";
import { test } from "node:test";
import { appTag, checkAppReleaseTag, latestAppTag } from "./app-release-tag.ts";

const cargoToml = `
[workspace]
members = ["crates/app"]

[workspace.package]
version = "1.2.3"
`;

test("the new app's tag is the app version behind its own prefix", () => {
  assert.equal(appTag("1.2.3"), "app-v1.2.3");
  assert.deepEqual(checkAppReleaseTag("app-v1.2.3", cargoToml), { ok: true, version: "1.2.3" });
});

test("a tag that differs from the app version is refused", () => {
  const check = checkAppReleaseTag("app-v1.2.4", cargoToml);
  assert.equal(check.ok, false);
  assert.match(check.ok ? "" : check.error, /app-v1\.2\.4 does not match the app version 1\.2\.3/);
});

test("the Tauri app's tag is refused, so one tag never releases both apps", () => {
  assert.equal(checkAppReleaseTag("v1.2.3", cargoToml).ok, false);
});

test("a missing version is reported", () => {
  const check = checkAppReleaseTag("app-v1.2.3", "[package]\nname = 'x'\n");
  assert.deepEqual(check, { ok: false, error: "Cargo.toml has no version in [workspace.package]" });
});

test("the latest release of the new app is its highest version, whatever the order", () => {
  assert.equal(
    latestAppTag(["v0.3.0", "app-v0.2.0", "app-v0.10.1", "app-v0.9.9", "v9.0.0"]),
    "app-v0.10.1",
  );
});

test("there is no latest release before the new app's first", () => {
  assert.equal(latestAppTag(["v0.1.0", "v0.1.1", "app-vnext"]), undefined);
});
