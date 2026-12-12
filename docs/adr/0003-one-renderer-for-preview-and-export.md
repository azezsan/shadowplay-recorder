# One renderer for preview and export

The picture seen while editing must match the exported file exactly. Kairos has two renderers, one for the preview and one for the export, and keeps them alike by hand. We have one renderer, drawing on the graphics card, that renders both: the editor's preview and the export call the same code with the same edit, so they cannot drift apart. The player shows frames through it too, which is also where an HDR recording is brought down to normal brightness.

It is drawn with wgpu (`docs/apis/wgpu.md`) and lives in `crates/render`. It always draws off screen and hands the frame back as bytes in memory, because that is the only thing the window can show (`docs/adr/0001-gpui-window.md`) and it is what the encoder takes. Preview and export differ only in the size they ask for.

## Consequences

- An effect is written once. There is no preview-only shortcut and no export-only path to keep in step.
- The preview costs what the export costs per frame, so the preview is capped in size rather than simplified: a frame for the window is at most 1920 pixels wide and no larger than the window.
- The renderer is tested by comparing rendered frames with stored pictures, and that covers the export's picture as well.
- Every frame shown is copied three times after it is decoded: up to the graphics card, back to memory, and up again by the window. In the player this happens on the decoder thread, so a draw of the window does not wait for it.
- A machine without a graphics card draws on the processor (Windows' software adapter), slowly but the same.
- An HDR picture reaches the renderer in its own signal, ten bits a colour. The decoder no longer flattens it to eight bits first.

## Measurements

- **On the gaming PC (#26): none yet.** #26 asks for dropped pictures and processor use at 1080p60 and 1440p60, with and without a game in front. It had no numbers when the renderer was built (2026-12-11), and what it would have measured is the path before the renderer. It should be run on a build that has the renderer, since the renderer adds two of the three copies above. If more than 1 picture in 100 drops, the faster frame path #26 names is the next step: decode on the card, draw there, and show the texture without bringing it back.
- **On the development Mac (Apple M4, Metal, debug build):** not measured as a rate. The renderer's own tests draw 320 by 240 frames in well under a millisecond each; that says nothing about 1080p60 on Windows.
