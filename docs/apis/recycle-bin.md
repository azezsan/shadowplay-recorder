# The Recycle Bin

What the library relies on to send a file to the Windows Recycle Bin (`recycle` in `crates/core/src/platform/windows.rs`, behind `recorder_core::library::Bin`). Read from Microsoft's documentation of `IFileOperation`, `IFileOperationProgressSink` and `_TRANSFER_SOURCE_FLAGS` on 2026-12-10.

## Version

| Crate          | Version | Features added     |
| -------------- | ------- | ------------------ |
| `windows`      | `0.62`  | `Win32_System_Com` |
| `windows-core` | `0.62`  | none               |

`windows-core` is named directly because the code `windows::core::implement` writes refers to it by that name. Both were already in `Cargo.lock`.

## The danger

The shell deletes a file for good when the Recycle Bin cannot take it: a file bigger than the bin's size on that disk, a disk whose bin is switched off, a network share, some removable disks. Asked not to show its windows, it does so in silence. The reference app lost files this way through a library wrapper. The project's rule is that only the user's yes deletes a file for good, so the call is built to refuse instead.

## What the project relies on

- **`IFileOperation::DeleteItem` then `PerformOperations`,** one file per operation, on a thread made for the call and set up as a single-threaded apartment (`CoInitializeEx(COINIT_APARTMENTTHREADED)`).
- **The operation flags, all set on purpose:**
  - `FOF_ALLOWUNDO` and `FOFX_RECYCLEONDELETE` ask for the bin.
  - `FOF_SILENT` and `FOF_NOERRORUI` keep the shell's progress and error windows away. `FOFX_EARLYFAILURE` makes an error stop the operation.
  - `FOF_NOCONFIRMATION` answers yes to the shell's everyday questions.
  - `FOF_WANTNUKEWARNING` "partially overrides `FOF_NOCONFIRMATION`": the shell still warns when a file is "being destroyed during a delete operation rather than recycled". It is the second line of defence, below.
- **`IFileOperationProgressSink::PreDeleteItem` is called before the file is touched,** with `dwFlags` holding `TSF_DELETE_RECYCLE_IF_POSSIBLE` (0x80) when the file is going to the bin. An error returned from it cancels the delete ("the delete operation and all subsequent operations pending … are canceled"). The project returns `E_ABORT` when the flag is missing and reports the file as refused.
- **`PostDeleteItem`'s `psiNewlyCreated`** is the file in the bin, and null "if the item was fully deleted". The project logs an error if it ever sees null after a success. That would be too late to help, and is there so a failure of the two defences is not silent.
- **The proof of success is the file being gone** from where it was. `PerformOperations` can return success for an operation that was stopped.
- **A file held open by another program** is found before the shell is asked: opening it with no sharing fails with `ERROR_SHARING_VIOLATION` (32) or `ERROR_LOCK_VIOLATION` (33). The same two codes from a rename or a delete mean "in use" (`platform::is_in_use`).

## The two defences, and what each rests on

1. `PreDeleteItem` refuses a file the shell is not going to recycle. Microsoft documents the flag and the cancelling; it does not say in so many words that the flag is absent for a file too big for the bin. That is how the flag is used in practice, and it is not proven here.
2. If the first did not catch a file, `FOF_WANTNUKEWARNING` makes the shell ask the user in a window of its own before it destroys the file.

Either way no file is destroyed without a question. Which of the two the user sees is what the owner's check must find out.

## On macOS

`recycle` in `platform/other.rs` moves the file to `~/.Trash` so the app can be tried. A file on another disk than the Trash is refused, which gives the app's own question something to be tried with. Tests use `library::testing::FakeBin` and never reach either.

## Not verified

All of the Windows side. It compiles for Windows and has never run. The owner's check (#48) must cover:

- A normal file goes to the Recycle Bin, is restorable from it, and no Windows window appears.
- A file bigger than the bin's size (Recycle Bin properties, "Custom size", set it small): the file stays, and the app's bar asks. If a Windows window asks instead, defence 1 does not work as assumed and the app's refusal must be done another way.
- The same with the bin switched off for the disk ("Don't move files to the Recycle Bin"), on a network share, and on a USB stick.
- A file open in another program (a video playing in another player) is skipped with the "in use" notice and stays listed.
- A path longer than 260 characters and a file in a OneDrive folder.
