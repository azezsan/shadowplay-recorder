# The built-in recorder is the only recorder, behind an interface and in a child process

Today's app drives NVIDIA ShadowPlay, which ties it to NVIDIA cards and to a debug port in the NVIDIA overlay. The rewrite records by itself with libobs, the engine of OBS Studio, on NVIDIA, AMD and Intel cards, and ShadowPlay is dropped rather than kept as a second recorder. The owner compared the two on 2026-12-10: OBS's engine matched ShadowPlay for picture and cost, Deadlock accepted its game capture, and a ShadowPlay file in progress cannot be played back, which look-back needs.

The recorder still sits behind an interface, and libobs runs in a child process the engine supervises.

- **Behind an interface**, so that the engine is tested with a fake recorder and the libobs bindings, which are young and have one main author, stay replaceable.
- **In a child process**, so that a graphics driver crash cannot take the app down and the window's graphics work cannot stall capture.

## Considered options

- **Keep ShadowPlay beside the built-in recorder.** Rejected: two recorders to test and explain, for no gain the comparison could measure.

## Consequences

- Today's app keeps its ShadowPlay recorder until the rewrite replaces it. The overlay client, the overlay repair and `docs/apis/nvidia-overlay.md` are deleted then.
- The OBS runtime ships as the official, unmodified, signed build. Anti-cheat acceptance rests on OBS's signature, so its files are never rebuilt or patched.
