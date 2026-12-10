# SQLite

What the library's index (`crates/core/src/library/index.rs`) relies on. Checked against crates.io on 2026-12-10.

## Versions

| Crate            | Version | Licence | From                                 |
| ---------------- | ------- | ------- | ------------------------------------ |
| `rusqlite`       | `0.44`  | MIT     | `rusqlite/rusqlite`                  |
| `libsqlite3-sys` | `0.41`  | MIT     | the same repository; SQLite's C code |

SQLite itself is in the public domain.

## What the project relies on

- **SQLite is compiled into the app** (`rusqlite`'s `bundled` feature). Nothing is installed and no DLL ships. The build needs a C compiler: the Windows runner has MSVC, and macOS has clang.
- **One connection, one thread at a time.** `Connection` can move between threads and cannot be shared, so the app keeps the index behind a mutex (`crates/app/src/library.rs`).
- **`PRAGMA user_version`** counts the migrations applied. It starts at 0 in a new file.
- **A file that is not a database is only found out on first use**, not on open. `Index::open` runs its migrations at once for that reason, and starts the file again if they fail.
- **`INSERT … ON CONFLICT (path) DO UPDATE`** (SQLite 3.24 or later; the bundled one is newer) writes a row whether or not it exists.
- **A transaction per refresh.** Reconciling a folder of thousands of files is one transaction, so it costs one write to disk.

## Not relied on

Write-ahead logging, full-text search, and reading the file from two processes. The index is a cache: if it is lost or damaged the app makes a new one (`docs/adr/0005-file-system-is-the-librarys-truth.md`).
