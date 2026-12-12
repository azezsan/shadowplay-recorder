# wgpu

What the render area (`crates/render`) relies on to draw frames on the graphics card. Checked against crates.io and wgpu's source on 2026-12-10.

## Version

| Part   | Version | Licence           | From          |
| ------ | ------- | ----------------- | ------------- |
| `wgpu` | `31`    | MIT or Apache-2.0 | `gfx-rs/wgpu` |

wgpu releases a new major version about every three months and each one changes the API. Raise it deliberately, and run the renderer's tests on both systems when you do.

Built with three features only: `dx12` (Windows), `metal` (macOS) and `wgsl` (the shader language). No Vulkan and no OpenGL: every Windows 10 and 11 machine has Direct3D 12. GPUI draws the window with Direct3D 11, which wgpu does not have, so the renderer and the window cannot share a device or a texture.

## What the project relies on

- **A device without a window.** `Instance::request_adapter` with no surface gives the system's graphics card, and nothing is ever presented: the renderer draws into a texture and reads it back.
- **A machine without a graphics card** still has an adapter on Windows: the Microsoft Basic Render Driver (WARP), which draws on the processor. wgpu gives it when `force_fallback_adapter` is set, and the renderer asks for it only after the plain request found nothing. That is what CI's Windows runner draws with. `Renderer::is_software` says when it is in use. macOS always has Metal.
- **Shaders for Direct3D 12 are compiled by FXC**, the compiler in every Windows (`d3dcompiler_47.dll`). wgpu's default (`Dx12Compiler::Auto`) would load a `dxcompiler.dll` from the path if one is there, so the renderer sets `Fxc` itself. Nothing is shipped for it.
- **Pictures go up with `Queue::write_texture`** and frames come back with `copy_texture_to_buffer`, `Buffer::map_async` and `Device::poll(PollType::wait_indefinitely())`. Each is a whole copy of the picture. A row in the read-back buffer starts on a multiple of 256 bytes (`COPY_BYTES_PER_ROW_ALIGNMENT`), so the padding is cut off row by row.
- **`Bgra8Unorm` and `Rgb10a2Unorm`** textures, neither marked sRGB, so bytes are read and written as they are. `Rgb10a2Unorm` has red in the lowest ten bits of a 32-bit number, which is FFmpeg's `x2bgr10le`.
- **One small uniform buffer** (16 bytes, written with `Queue::write_buffer` before each draw) tells the vertex stage which area of the picture fills the viewport. It is how a zoom is drawn. The same buffer goes on, for the fragment stage, with the boxes a frame blurs (288 bytes in all: a fixed array of 16 boxes, since a uniform array has a fixed length).
- **A picture's texture has mip levels**, and the renderer fills them itself: wgpu makes none. Each level is drawn from the one above in a render pass of its own, with the level above bound as a view of that one level (`base_mip_level`, `mip_level_count: Some(1)`), so the texture also needs `RENDER_ATTACHMENT`. One texture may be read at one level and drawn into at another in the same pass. They are drawn only for a frame that blurs something. The sampler's `mipmap_filter` is `MipmapFilterMode::Linear`, and every read names its level (`textureSampleLevel`), so nothing depends on the level the card would pick.
- **A second bind group** (group 1, one 48-byte uniform buffer per canvas: three rows of four `f32`, laid out as three `vec4<f32>`) holds the colours: each of red, green and blue of a drawn pixel is a row's weighted sum of the three plus a constant. It is written only when the numbers change. WGSL reserves the word `from`, among others; a shader that uses one as a name fails to parse, and wgpu reports that only through the device's uncaptured-error handler, after which every draw comes out black.
- **A second pipeline for transitions** (`crates/render/src/transition.wgsl`, built the first time a transition is drawn): two frames already drawn at the result's size are uploaded as `Bgra8Unorm` textures and mixed by one fragment entry point, with a 16-byte uniform for the kind and how far it has come. It uses nothing of wgpu the first pipeline does not: `textureSampleLevel`, `select`, `if`, no blending state and no second render target.
- **Errors nobody asked about panic** unless `Device::on_uncaptured_error` is set. The renderer sets it to write to the log.
- **A device and a queue may be used from any thread.** The app has one renderer; the player draws on its decoder thread and thumbnails on theirs.
- **Futures need no runtime off the web.** `request_adapter` and `request_device` finish without being woken by anything but themselves, so the renderer runs them with a few lines of its own.

## Not verified

Nothing here has run on Windows: Direct3D 12 on a real card, WARP on the CI runner, and FXC compiling the shader (wgpu turns the WGSL into HLSL for it). The first CI run on a pull request is the first proof.
