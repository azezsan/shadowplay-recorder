// Runs every check the project has, in order, and stops at the first failure.
// This is the one command that says whether a change is good: `pnpm check`.

import { spawnSync } from "node:child_process";
import process from "node:process";
import { withFfmpegOnPath } from "./ffmpeg.ts";

const onWindows = process.platform === "win32";

const steps: [name: string, command: string][] = [
  // First: the Rust build links FFmpeg, and the tests make videos with it.
  ["FFmpeg is set up", "node scripts/ffmpeg.ts"],
  // Generators first: the UI bundle is embedded by the Rust build, and a
  // debug build of the app regenerates the TypeScript bindings.
  ["build the UI", "pnpm ui:build"],
  ["generate the bindings", "cargo run -p shadowplay-recorder -- --export-bindings"],
  ["bindings are up to date", "git diff --exit-code -- src/lib/bindings.ts"],
  ["Rust tests", "cargo test --workspace --no-fail-fast"],
  ["script tests", 'node --test "scripts/*.test.ts"'],
  ["Prettier", "pnpm exec prettier --check ."],
  ["ESLint", "pnpm exec eslint ."],
  ["svelte-check", "pnpm exec svelte-check --tsgo --tsconfig ./tsconfig.json"],
  ["rustfmt", "cargo fmt --all --check"],
  ["Clippy", "cargo clippy --workspace --all-targets -- -D warnings"],
  // Off Windows, also lint the core, the recorder process and the site window
  // for Windows, where the core's platform layer, the recorder's capture code
  // and the site window's platform code are the real ones. Neither shell crate
  // can be cross-checked this way; for the new app, GPUI's build script needs
  // a Windows resource compiler. SQLite's C code cannot be compiled for
  // Windows here either (no Windows headers), and a lint links nothing, so
  // the two variables tell its build script to expect a ready-made library
  // and compile none. See docs/apis/sqlite.md.
  ...(onWindows
    ? []
    : ([
        [
          "Clippy for Windows",
          "LIBSQLITE3_SYS_USE_PKG_CONFIG=1 SQLITE3_LIB_DIR=. cargo clippy -p recorder-core -p recorder-process -p recorder-site-window --all-targets --target x86_64-pc-windows-msvc -- -D warnings",
        ],
      ] satisfies [string, string][])),
  ["cargo-deny", "cargo deny check"],
  ["pnpm audit", "pnpm audit"],
  ["gitleaks", "gitleaks dir . --no-banner --redact"],
];

for (const [name, command] of steps) {
  console.log(`\n── ${name}: ${command}`);
  // On Windows the test programs load FFmpeg's DLLs from the path.
  const env = withFfmpegOnPath(process.env);
  const result = spawnSync(command, { stdio: "inherit", shell: true, env });
  if (result.status !== 0) {
    console.error(`\n✗ ${name} failed`);
    process.exit(result.status ?? 1);
  }
}
console.log("\n✓ all checks passed");
