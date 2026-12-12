# The file system is the library's truth, with a SQLite index

The library lists every recording, clip, screenshot and export under the recordings folder, including files other programs put there, and the folder may be synced by a cloud program or changed in Explorer at any time. So the files themselves are the truth: an item exists because its file does. A SQLite index in the app's data folder caches what is slow to read from a file (length, picture size, thumbnails) and holds what only the app knows (kept, made by the app, match id, marks, temporary links).

Losing or deleting the index loses no video. It is rebuilt from the folder.

## Considered options

- **A database as the truth, with files as its storage.** Rejected: a file moved, renamed or deleted outside the app would leave the library wrong, and a lost database would orphan every video.
- **No index, reading the folder each time.** Rejected: probing every video on each listing is too slow, and the kept mark needs somewhere to live.

## Consequences

- The library must reconcile the index with the folder, and the folder wins every disagreement.
- What only the index knows (the kept mark, marks, which files the app made) is lost with it. A retention rule deletes only files the index says the app made, so a lost index makes the rules delete less, never more.
