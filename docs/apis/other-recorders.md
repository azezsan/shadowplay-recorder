# Other recorders

How the app tells that another program is recording games on the PC (`recorder_core::notices`, `OTHER_RECORDERS`). Each is told to the user once. **None of these signs has been checked on a Windows PC**: they come from the sources named below and from memory, and are for the owner to check. A wrong sign only means that recorder is never mentioned.

## Game Bar's background recording

- **Sign**: under `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\GameDVR`, the DWORD `HistoricalCaptureEnabled` is `1`, and `AppCaptureEnabled` is not `0`.
- `HistoricalCaptureEnabled` is the switch Windows Settings calls "Record what happened" (Gaming > Captures), earlier "Record in the background while I'm playing a game". `AppCaptureEnabled` is the switch for Game Bar recording at all.
- **Source**: community guides that set the value with a `.reg` file, such as [ElevenForum's](https://www.elevenforum.com/t/enable-or-disable-record-what-happened-for-gaming-captures-in-windows-11.17900/); Microsoft does not document the value. Read 2026-12-10.

## ShadowPlay's Instant Replay

- **Sign**: under `HKEY_CURRENT_USER\Software\NVIDIA Corporation\Global\ShadowPlay\NVSPCAPS`, the binary value `{1B1D3DAA-601D-49E5-8508-81736CA28C6D}` exists and its first byte is not zero.
- **Source**: memory of scripts that switch Instant Replay on through this value. A search on 2026-12-10 found nothing that confirms it, and the NVIDIA app may keep the switch elsewhere. **This is the least sure sign here.**
- A surer way exists and is not built: NVIDIA's own local HTTP service answers whether Instant Replay is on (the open-source `keep-instant-replay-on` tool asks it at `/ShadowPlay/v.1.0/InstantReplay/Enable`). It needs the port and secret from a memory-mapped file.

## Medal and SteelSeries Moments

- **Sign**: a process named `Medal.exe` or `MedalEncoder.exe`; a process named `SteelSeriesCaptureSvc.exe`.
- **Source**: memory. SteelSeries's GG 4.0 release notes name a "SteelSeries Capture Service Launcher" that runs only while Moments capture is on, which fits but does not give the file name.

## Not looked for

- "Any process holding an NVIDIA encoder session" (the recorder reference's catch-all). It needs NVIDIA's management library (`nvml.dll`, `nvmlDeviceGetEncoderSessions`), which nothing in the app loads yet.
- OBS, on purpose: it records only when its user tells it to.

## What to check on a PC

1. Switch Game Bar's background recording on and off in Windows Settings and read the two values each time.
2. Switch Instant Replay on and off in the NVIDIA app and read the `NVSPCAPS` value each time.
3. With Medal and with SteelSeries GG's Moments recording, read the process names in Task Manager's Details tab.
