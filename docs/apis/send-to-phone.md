# Send to phone

Recorded 2026-12-11. Send to phone hands videos and screenshots to a phone that scans a QR code, over the home network, with no account. The listener is the core's own (`recorder_core::share::phone`, about 400 lines on `std::net`); no web server crate is used. This file says what is exposed, and what the project relies on from Windows, from phones and from two crates.

## What is exposed, and for how long

The rules are in the doc comment of `crates/core/src/share/phone/server.rs` and are pinned by its tests. In short:

- **Where**: plain HTTP on the PC's home-network address only (the listener is bound to that one address, not to all of them), on a port the system picks. A device whose own address is not private, link-local or loopback is answered 404.
- **What**: the page at `/<code>`, and each file chosen for this share at `/<code>/<number>` (play or show) and `/<code>/<number>/save` (save). Files are reached by number only; no name or path from a request is used. Everything else is 404, and so is every method but GET and HEAD.
- **The code** is 32 hex characters from 16 bytes of the system's random source (`getrandom`), new for every share and every "New code", compared in constant time.
- **To whom**: the first device (by its address) that asks with the right code. Every other device gets 404 from then on, with or without the code.
- **How long**: ten minutes, or until every file was saved whole once, or until the card closes (which also happens when the window closes), whichever is first. Then the port is closed. A save running at the ten minutes or at the last file's end is finished; closing the card cuts everything off.
- **Limits**: 8 connections at once, one answer per connection, 10 s to send the request's first lines (8 kB at most), 30 s for the phone to take the next piece.
- **Headers**: `Cache-Control: no-store`, `Referrer-Policy: no-referrer`, `X-Content-Type-Options: nosniff` on every answer; the page also has a content security policy that lets it load only itself and the share's files.
- **Never logged**: the address, the code, the files' names and paths. The log says only how many files a share has and that it ended.
- **The window** is left out of screen captures while the code shows, so a stream or a recording of the screen does not show the code.

What this does not protect against: the traffic is plain HTTP, so someone listening on the same network can see the address (and with it the code) and the files while they are sent. The first-device rule is what keeps a code read that way from opening anything once the phone has connected; before the phone connects, whoever has the code can be the first device.

## What the project relies on

### Windows

- **`GetAdaptersAddresses`** (`iphlpapi`) with `GAA_FLAG_INCLUDE_GATEWAYS` lists each adapter's friendly name, description, `OperStatus`, `IfType`, IPv4 addresses and whether it has a gateway. 15 kB is the buffer Microsoft says to start with; `ERROR_BUFFER_OVERFLOW` (111) gives the size needed. The core reads it in `platform::network_adapters`.
- **Virtual and VPN adapters cannot be told by a flag.** They are passed over by words in their name or description (`NOT_HOME` in `crates/core/src/share/phone.rs`: Hyper-V, vEthernet, WSL, Docker, VMware, VirtualBox, Tailscale, WireGuard and similar), and by `IfType` for tunnels, dial-up links and the loopback. A new product needs a word added there.
- **A home address** is a private IPv4 one (10/8, 172.16/12, 192.168/16). The adapter with a gateway is taken first.
- **A listening socket needs no administrator rights.** The first time, Windows Defender Firewall asks whether to allow the app; the card says "allow private networks only". The app does not touch the firewall. If the user refuses, the phone cannot connect and the code expires.
- **`SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`** leaves a window out of screen captures (Windows 10 version 2004 and later); `WDA_NONE` puts it back. It works only on a top-level window of the calling process. The core does it in `platform::hide_window_from_capture`; the app gets the window's handle from GPUI through `raw-window-handle`.

### Phones

- **A phone's camera opens an `http://` address from a QR code** in its browser. Some scanner apps open their own in-app browser; the first-device rule goes by the device's address, so moving from that to the real browser on the same phone still works.
- **A video is played with range requests.** Safari will not play a video from a server that does not answer `Range` with `206`; the listener does, for one range at a time.
- **Saving** is a link with the `download` attribute to `/save`, which answers with `Content-Disposition: attachment`. A file counts as saved when all of its bytes were sent for saving, in one answer or in parts.
- **Only H.264 at normal brightness in an MP4 plays on every phone**, so anything else is prepared first (`share::phone::plan`).

### Crates

- **`qrcode` 0.15** (no default features: no pictures, only the squares). `QrCode::new(bytes)` picks the smallest version at error correction M; `width()` is the side in squares and `to_colors()` the squares row by row. The app draws them with four light squares around, which a camera needs.
- **`getrandom` 0.4**: `getrandom::fill` fills a buffer from the system's random source (`ProcessPrng` on Windows) or fails. With no random bytes nothing is served.

## On macOS

For development only: `platform::network_adapters` answers the one address the system would send from (found with an unconnected UDP socket; nothing is sent), and the window cannot be hidden from capture.

## Not checked on a real PC and phone

All of the Windows calls were written on macOS against Microsoft's documentation and are only cross-linted for Windows. The tests play the phone with an HTTP client on the loopback address, and name the "second device" themselves, because one machine cannot reliably connect from two addresses. The owner's check must show:

- that the address chosen is the Wi-Fi or Ethernet one on a PC that also has Hyper-V, WSL, Docker or a VPN;
- that the firewall prompt appears once and that "private networks" is enough;
- that an iPhone and an Android phone open the page from the code, play the video, and save a video and a picture (and where the file lands);
- that "Save all" saves several files on both;
- that a second phone gets nothing;
- that the window is black or absent in OBS, in the Snipping Tool and in the app's own recordings while the code shows, and back after.
