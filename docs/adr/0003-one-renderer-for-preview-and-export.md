# One renderer for preview and export

The picture seen while editing must match the exported file exactly. Kairos has two renderers, one for the preview and one for the export, and keeps them alike by hand. We have one compositor, drawing on the graphics card, that renders both: the editor's preview and the export call the same code with the same edit, so they cannot drift apart. The player shows frames through it too, which is also where an HDR recording is brought down to normal brightness.

## Consequences

- An effect is written once. There is no preview-only shortcut and no export-only path to keep in step.
- The preview costs what the export costs per frame, so the preview is capped in size rather than simplified.
- The compositor is tested by comparing rendered frames with stored pictures, and that covers the export's picture as well.
