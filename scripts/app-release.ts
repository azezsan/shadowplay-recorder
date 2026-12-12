// Cuts a release of the new app (crates/app) from what is on main: `pnpm app:release`.
// Reads the app version from origin/main, tags that commit `app-v<version>`,
// pushes the tag, waits for the release workflow, and checks what it published:
// the assets, and that the Tauri app's updater cannot see the release.
// Bump the version in a PR first; this script never edits files.
// `pnpm release` (release.ts) is the same for the Tauri app.

import { execFileSync, spawnSync } from "node:child_process";
import process from "node:process";
import { setTimeout as sleep } from "node:timers/promises";
import { appTag } from "./app-release-tag.ts";
import { workspaceVersion } from "./release-tag.ts";

const WORKFLOW = "release-app.yml";

/** What a release of `version` must carry for friends to install and copies to update. */
export function missingAppAssets(names: string[], version: string): string[] {
  const missing: string[] = [];
  if (!names.some((n) => n.endsWith("-Setup.exe"))) missing.push("the Setup (*-Setup.exe)");
  if (!names.some((n) => n.endsWith(`-${version}-full.nupkg`)))
    missing.push(`the update package (*-${version}-full.nupkg)`);
  if (!names.includes("releases.win.json")) missing.push("the release feed (releases.win.json)");
  return missing;
}

export type PublishedRelease = {
  tag: string;
  isPrerelease: boolean;
  isDraft: boolean;
  assets: string[];
};

/**
 * Why the Tauri app's updater could be handed this release, if it could. It
 * reads `latest.json` from the repository's latest release, and GitHub never
 * makes a pre-release the latest. Empty when the release is safely hidden.
 */
export function hiddenFromTheTauriApp(release: PublishedRelease, latestTag: string): string[] {
  const problems: string[] = [];
  if (release.isDraft) problems.push("it is still a draft");
  if (!release.isPrerelease) problems.push("it is not a pre-release");
  if (latestTag === release.tag) problems.push("it is the repository's latest release");
  if (release.assets.includes("latest.json"))
    problems.push("it carries latest.json, the Tauri updater's file");
  return problems;
}

function fail(message: string): never {
  console.error(`✗ ${message}`);
  process.exit(1);
}

function run(command: string, ...args: string[]): void {
  console.log(`$ ${command} ${args.join(" ")}`);
  const result = spawnSync(command, args, { stdio: "inherit" });
  if (result.status !== 0) process.exit(result.status ?? 1);
}

function read(command: string, ...args: string[]): string {
  return execFileSync(command, args, { encoding: "utf8" }).trim();
}

if (import.meta.main) {
  run("git", "fetch", "--tags", "origin", "main");
  const commit = read("git", "rev-parse", "origin/main");
  const version = workspaceVersion(read("git", "show", `${commit}:Cargo.toml`));
  if (!version) fail("origin/main's Cargo.toml has no [workspace.package] version");
  const tag = appTag(version);
  if (read("git", "tag", "--list", tag)) {
    fail(`${tag} already exists; bump the version in Cargo.toml in a PR first`);
  }

  run("git", "tag", tag, commit);
  run("git", "push", "origin", `refs/tags/${tag}`);

  let runId = "";
  for (let attempt = 0; attempt < 30 && !runId; attempt++) {
    runId = read(
      "gh",
      ...["run", "list", "--workflow", WORKFLOW, "--branch", tag],
      ...["--json", "databaseId", "--jq", ".[0].databaseId // empty"],
    );
    if (!runId) await sleep(5000);
  }
  if (!runId) fail(`no release workflow run appeared for ${tag}`);
  run("gh", "run", "watch", runId, "--exit-status");

  const view = JSON.parse(
    read("gh", "release", "view", tag, "--json", "assets,isDraft,isPrerelease"),
  ) as { assets: { name: string }[]; isDraft: boolean; isPrerelease: boolean };
  const release = { ...view, tag, assets: view.assets.map((asset) => asset.name) };
  const missing = missingAppAssets(release.assets, version);
  if (missing.length) fail(`release ${tag} is missing ${missing.join(", ")}`);
  // The latest release is what the Tauri app's updater reads.
  const latestTag = read("gh", "api", "repos/{owner}/{repo}/releases/latest", "--jq", ".tag_name");
  const exposed = hiddenFromTheTauriApp(release, latestTag);
  if (exposed.length) {
    fail(
      `release ${tag} can reach the Tauri app's updater: ${exposed.join(", ")}. ` +
        `Fix it now with: gh release edit ${tag} --prerelease`,
    );
  }
  console.log(`✓ released ${tag}: ${release.assets.join(", ")}`);
}
