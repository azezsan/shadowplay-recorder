# Instant replay's ring file

Recorded 2026-12-11, for ticket #82. Instant replay is kept in a ring file on disk unless the player chooses memory. This page says what is in the file, how it is encrypted, where its key lives and who can read it. The format is `recorder_core::replay_ring`; where the file goes and when a clip is recovered is `recorder_core::replay_disk`.

## Where the ring is

- One file of a fixed size, made at its whole size before anything is written: the highest bitrate of the chosen quality × the kept seconds × 1.25, plus 64 MB. It is only made where that much and 1 GB more is free.
- In `%LocalAppData%\recorder-app\replay`, or on another fixed drive in `<drive>:\.recorder-app-replay\<account name>`, a hidden folder. An SSD is preferred; a folder inside the recordings folder or inside a cloud folder (OneDrive, Dropbox, Google Drive) is never used.
- Named `replay-<time>.ring`, with its key beside it as `replay-<time>.ring.key`.
- Removed with its key when instant replay stops, when the setting changes, when the ring fails, and when the app ends. A ring whose recorder process or app ended without a word stays: the next start reads it for "Clip recovered" and then removes it. A key without a ring is removed at the next start.

## What is in the file

| Part                         | Encrypted | Holds                                                                                                                              |
| ---------------------------- | --------- | ---------------------------------------------------------------------------------------------------------------------------------- |
| File header, 4096 bytes      | no        | a magic number, the format version, the block size, the number of slots, the kept seconds, when it began, a random 16-byte ring id |
| Each slot's header, 32 bytes | no        | a magic number, the block's number, the length of its contents, when it was sealed                                                 |
| Each slot's contents         | **yes**   | the streams (codec, the codec's header, picture size, frame rate, sample rate) and the encoded pictures and sound with their times |
| Each slot's tag, 16 bytes    | –         | the cipher's check over the contents, the slot's header and the ring id                                                            |

So everything the game showed and everything the microphone and the PC's sound said is encrypted. What is plain is how big the ring is, when it began, and when each block was sealed, which shows when the recorder was running and roughly how busy the picture was.

## The cipher

- **AES-256-GCM** from the `aes-gcm` crate (0.10, RustCrypto; audited by NCC Group in 2020), with the `zeroize` feature. Nothing about the cipher is the project's own.
- **One fresh 256-bit key per ring**, from the operating system's random numbers (`OsRng`). A key is never used for a second ring.
- **The nonce is the block's number** (64 bits, little-endian, then four zero bytes). A ring's writer seals each block number exactly once and never goes back, so a key never sees a nonce twice. At 4 MiB a block, 2^64 blocks cannot be reached.
- **The associated data** is the ring id and the slot's header. A block moved to another slot, taken from another ring, renumbered or re-timed fails the check and is skipped by the reader, as is a block that was cut off mid-write.
- The key is held in memory in a type that wipes it when dropped and that prints as `Key(..)`.

## Where the key lives

- The recorder process makes the key and hands it to Windows' **Data Protection API** (`CryptProtectData`, with `CRYPTPROTECT_UI_FORBIDDEN` and the purpose text `shadowplay-recorder instant replay ring key v1` as extra entropy). What comes back is written to the `.ring.key` file. The key itself is never written anywhere: not to the settings, the log, the report, the protocol between the app and the recorder process, or the ring.
- To read a ring (for a save, or after a crash) the app asks DPAPI to unwrap the `.ring.key` file. Windows does that only for the same Windows account on the same PC.
- Where DPAPI is not available (macOS, where the app is developed) the key cannot be protected, so no ring is made and instant replay is kept in memory, with the notice.

## What this protects against, and what it does not

Protects:

- **Another Windows account on the PC, or someone reading the drive from outside Windows** (a second system, the drive in another PC, a copy of the folder), cannot read what was on screen or said: they have the ring and the wrapped key, and no way to unwrap it without the account's sign-in secret.
- **A ring left behind** by a crash, or space the ring once used on the drive, holds nothing readable once its `.ring.key` is gone.
- **A changed or damaged block** is noticed and left out of a clip; it is never decoded.

Does not protect:

- **Anything that runs as the same Windows account.** Any program the player runs can ask DPAPI for the key, as the app does. The extra entropy is in the app's source, so it is no secret.
- **An administrator of the PC**, who can act as the player, and anyone who knows the account's password.
- **The saved clip.** A clip made from the ring is a normal MP4 in the recordings folder.
- **The journal** (`replay-journal.json` in the app's data folder): the name of the game in front and a time, in plain text, used to decide whether a clip is recovered.
- **The plain parts listed above**, and the fact that a ring exists.
- **Removal or damage.** Anyone who can write the folder can delete or spoil the ring; the player then loses the replay, not their privacy.
- **Memory.** The packets and the key are in the recorder process's memory while it runs, as they are when instant replay is kept in memory.

The ring is not synced to disk as it is written, for speed. After a power cut the newest blocks may be missing or cut off; the reader leaves them out.

## Not known yet

Everything that needs Windows: that `CryptProtectData` and `CryptUnprotectData` round-trip a key between the recorder process and the app; that the seek-penalty query tells an SSD from a hard disk; that the folder on another drive is hidden; that making the ring at its whole size is quick on NTFS; that the writer's thread at the lowest priority keeps up with the highest quality, and what happens at the 512 MB backlog; that a ring can be removed while a reader still has it open; and that a clip is recovered after a real crash or power cut.
