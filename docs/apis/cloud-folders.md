# Cloud folders

What the app relies on to find a OneDrive, Dropbox or Google Drive folder, to tell whether a file's content is on the PC, and to have a provider free a file's local copy. The rules are in `crates/core/src/cloud.rs`; the Windows calls are at the end of `crates/core/src/platform/windows.rs`, behind `recorder_core::cloud::Pc`. Read on 2026-12-11 from Microsoft's "File Attribute Constants" and Dropbox's "How to find the Dropbox folder on a computer". The rest comes from the reference app's behaviour (spec #21, "Cloud folders") and is marked as such.

## Version

No new crate. `windows` `0.62` with `Win32_Storage_FileSystem` and `windows-registry` `0.6` were already in use.

## Finding each provider's folder

Only a folder that exists counts. A provider with several folders is offered once, by its first.

| Provider     | Where                                                                                                                         | Source                                                                                                                                              |
| ------------ | ----------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| OneDrive     | The environment variables `OneDrive`, `OneDriveConsumer` and `OneDriveCommercial`, in that order                              | The reference app. Microsoft documents none of the three.                                                                                           |
| OneDrive     | `UserFolder` (a string) in each key under `HKEY_CURRENT_USER\Software\Microsoft\OneDrive\Accounts` (`Personal`, `Business1`, …) | The reference app. Microsoft's pages name the `Accounts\Business1` key and not this value.                                                          |
| Dropbox      | `%LOCALAPPDATA%\Dropbox\info.json`, then `%APPDATA%\Dropbox\info.json`: the `path` of `personal`, then of `business`          | Dropbox's help page documents both places and the `personal`/`business` keys with `path`.                                                           |
| Google Drive | A built-in disk (`GetDriveTypeW` says `DRIVE_FIXED`) whose name (`GetVolumeInformationW`) is "Google Drive": `<disk>\My Drive` | The reference app. Google documents neither the disk's type nor its name.                                                                           |
| Google Drive | `%USERPROFILE%\My Drive`                                                                                                      | The reference app: where a mirrored Google Drive is kept by default.                                                                                |

A recordings folder belongs to a provider when it is one of that provider's folders or inside one, compared part by part without regard to case.

**The provider is looked for again every time a retention rule runs** (`Engine::cloud_provider`), and every time the settings page is brought forward. The reference app learnt this the hard way: a provider signed into after the app started had files deleted from the cloud.

## Whether a file is on the PC

Read with `FindFirstFileW` on the file's own path, which lists it in its folder and never opens it.

| Attribute                              | Value        | Read as                                                                                   |
| -------------------------------------- | ------------ | ----------------------------------------------------------------------------------------- |
| `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` | `0x00400000` | Online only. "Not fully present locally"; reading it fetches it.                          |
| `FILE_ATTRIBUTE_RECALL_ON_OPEN`        | `0x00040000` | Online only. Microsoft says it "only appears in directory enumeration classes".           |
| `FILE_ATTRIBUTE_OFFLINE`               | `0x00001000` | Online only. The older mark for content that is stored elsewhere.                         |
| `FILE_ATTRIBUTE_UNPINNED`              | `0x00100000` | With none of the above: here, and asked to be freed ("leaving").                          |
| `FILE_ATTRIBUTE_PINNED`                | `0x00080000` | Not read. Cleared when a file is freed.                                                   |

The app asks this only of files in a OneDrive or Dropbox folder, once per file per scan. Nothing in the app opens an online-only file except to download it on purpose: the library makes no thumbnail from one and shows the one cached while the file was here.

## Freeing a local copy

- **Free:** `GetFileAttributesW`, then `SetFileAttributesW` with `FILE_ATTRIBUTE_UNPINNED` added and `FILE_ATTRIBUTE_PINNED` removed. It is what `attrib +U -P` and Explorer's "Free up space" do. The provider frees the content once the file is uploaded; until then the file reads as "leaving". The file is never deleted, moved or renamed.
- **Download:** `FILE_ATTRIBUTE_UNPINNED` is removed, then the whole file is read and thrown away, which makes the provider fetch it and waits until it has.
- Microsoft documents what the two pin attributes mean. It does not document that `SetFileAttributesW` may set them, nor what OneDrive or Dropbox do when it does.

## Is the provider running

A process named `OneDrive.exe`, `Dropbox.exe` or `GoogleDriveFS.exe` exists (`platform::is_process_running`). The names are from the reference app.

## On macOS

`platform/other.rs` finds no OneDrive account and no disk, says every file is here, and refuses to free one. Tests use `cloud::testing::FakePc` with real temporary folders, so detection is tested against real paths and a real `info.json`.

## Not verified

All of the Windows side. It is linted for Windows and has never run. A Windows PC with the providers installed must show:

- Each provider's folder is found: OneDrive personal, OneDrive for work beside it, Dropbox, Google Drive streaming (a disk) and mirroring (`My Drive` in the profile). A Google Drive disk in a language other than English may be named differently and would then not be found.
- A file freed in OneDrive shows the cloud icon in Explorer after it is uploaded, and is read as online only by the app. The same in Dropbox, whose current Windows client uses the same cloud files system; an older Dropbox with its own driver may ignore the attribute.
- Scanning a folder of online-only files downloads none of them (the provider's activity window stays quiet).
- Playing an online-only video downloads it first, and the provider does not free it again while it plays.
- With the provider's program closed the warning shows, and freeing a file still succeeds or fails cleanly.
