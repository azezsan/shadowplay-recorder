// One picture drawn into the frame.
//
// The vertex stage covers the viewport with one triangle; the viewport is
// the place the picture takes in the frame, so the viewport's corners are
// those of the area of the picture that is shown: all of it, or less
// where a part is zoomed. Each fragment entry point reads one kind of
// picture and writes colour at normal brightness, as a screen shows it
// (sRGB).

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var smooth_sampler: sampler;

// Zoom (#66): the area of the picture that fills the viewport, as left,
// top, width and height in shares of the picture.
struct Shown {
    area: vec4<f32>,
    // Blur (#69): how many boxes are blurred, and the side of the squares
    // a box is averaged over as a share of the box's shorter side. The
    // last two are not used.
    blur: vec4<f32>,
    // The boxes, each as left, top, width and height in shares of the
    // picture.
    blurs: array<vec4<f32>, 16>,
    // Vertical 9:16 (#67): x is 1 for a background, drawn mirrored left
    // to right; y is then the side of the squares all of it is averaged
    // over, as a share of the picture's shorter side.
    frame: vec4<f32>,
}
@group(0) @binding(2) var<uniform> shown: Shown;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
}

@vertex
fn corner(@builtin(vertex_index) index: u32) -> Corner {
    // (0,0), (2,0), (0,2): a triangle whose lower left half is the viewport.
    let at = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: Corner;
    out.position = vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
    // Vertical 9:16 (#67): a background is the area mirrored.
    var across = at;
    if shown.frame.x > 0.5 {
        across.x = 1.0 - at.x;
    }
    out.at = shown.area.xy + across * shown.area.zw;
    return out;
}

// ---- Blur (#69) ----
//
// The picture's texture has smaller copies of the picture as its further
// levels: in each, a pixel is the average of a square of four of the
// level before. What is under a box is read from the copy whose pixels
// are squares of the size the box asks for, as a blend of the nine
// around the place, so that no square shows as one. A box is a place in
// the picture, so a zoom carries it along with what it hides.

const MOST_BLURS: u32 = 16u;

// The level a place in the picture is read from: 0, the picture itself,
// outside every box.
fn blur_level(at: vec2<f32>) -> f32 {
    let size = vec2<f32>(textureDimensions(picture, 0));
    var level = 0.0;
    // Vertical 9:16 (#67): a background is blurred all over.
    if shown.frame.y > 0.0 {
        level = log2(max(min(size.x, size.y) * shown.frame.y, 1.0));
    }
    for (var i = 0u; i < MOST_BLURS; i++) {
        if f32(i) >= shown.blur.x {
            break;
        }
        let box = shown.blurs[i];
        if all(at >= box.xy) && all(at <= box.xy + box.zw) {
            let side = min(box.z * size.x, box.w * size.y);
            level = max(level, log2(max(side * shown.blur.y, 1.0)));
        }
    }
    return level;
}

// The picture at a place, blurred where a box hides it.
fn read(at: vec2<f32>) -> vec4<f32> {
    let level = blur_level(at);
    if level <= 0.0 {
        return textureSampleLevel(picture, smooth_sampler, at, 0.0);
    }
    let apart = exp2(level) / vec2<f32>(textureDimensions(picture, 0));
    var sum = vec4<f32>(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let weight = f32((2 - abs(x)) * (2 - abs(y)));
            let place = at + vec2<f32>(f32(x), f32(y)) * apart;
            sum += weight * textureSampleLevel(picture, smooth_sampler, place, level);
        }
    }
    return sum / 16.0;
}

// The whole picture over the whole viewport, and the picture as it is:
// how a smaller copy is drawn from the copy before it.
@vertex
fn whole(@builtin(vertex_index) index: u32) -> Corner {
    let at = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: Corner;
    out.position = vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
    out.at = at;
    return out;
}

@fragment
fn shrink(in: Corner) -> @location(0) vec4<f32> {
    return textureSampleLevel(picture, smooth_sampler, in.at, 0.0);
}

// A picture already at normal brightness goes through as it is.
@fragment
fn normal(in: Corner) -> @location(0) vec4<f32> {
    let colour = read(in.at);
    return coloured(vec4<f32>(colour.rgb, 1.0));
}

// ---- HDR down to normal brightness ----
//
// 1. The signal becomes light, in nits (candelas per square metre).
// 2. BT.2020's colours become BT.709's, the ones a normal screen has.
// 3. Brightness is brought down: `PAPER_WHITE` nits become the screen's
//    white, everything up to `KNEE` of that is left exactly as bright as it
//    was, and what is brighter, up to `PEAK` nits, is squeezed into the room
//    that is left. The three colours are scaled together, by the brightest
//    of them, so a bright colour keeps its hue instead of drifting to white.
// 4. Light becomes the screen's signal again (sRGB).

// The brightness HDR video gives a white page (BT.2408's reference white).
const PAPER_WHITE: f32 = 203.0;
// The brightest light kept apart from pure white. Brighter clips.
const PEAK: f32 = 1000.0;
// The share of the screen's range that is left untouched.
const KNEE: f32 = 0.75;

fn pq_to_nits(signal: vec3<f32>) -> vec3<f32> {
    let m1 = 0.1593017578125;
    let m2 = 78.84375;
    let c1 = 0.8359375;
    let c2 = 18.8515625;
    let c3 = 18.6875;
    let p = pow(max(signal, vec3<f32>(0.0)), vec3<f32>(1.0 / m2));
    let light = pow(max(p - c1, vec3<f32>(0.0)) / (c2 - c3 * p), vec3<f32>(1.0 / m1));
    return light * 10000.0;
}

fn hlg_to_nits(signal: vec3<f32>) -> vec3<f32> {
    let a = 0.17883277;
    let b = 0.28466892;
    let c = 0.55991073;
    let e = clamp(signal, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = e * e / 3.0;
    let high = (exp((e - c) / a) + b) / 12.0;
    let scene = select(high, low, e <= vec3<f32>(0.5));
    // HLG's light is relative to the scene; on a 1000-nit screen it is
    // shown with this lift of the mid-tones (BT.2100's gamma of 1.2).
    let brightness = dot(scene, vec3<f32>(0.2627, 0.6780, 0.0593));
    return scene * pow(max(brightness, 1e-6), 0.2) * 1000.0;
}

fn squeeze(level: f32) -> f32 {
    if level <= KNEE {
        return level;
    }
    let peak = PEAK / PAPER_WHITE;
    // From the knee to the peak, a curve that leaves the knee at the same
    // slope as the straight line below it and reaches white at the peak.
    let t = (level - KNEE) / (peak - KNEE);
    let slope = (peak - KNEE) / (1.0 - KNEE);
    return KNEE + (1.0 - KNEE) * slope * t / (1.0 + (slope - 1.0) * t);
}

fn to_screen_signal(light: vec3<f32>) -> vec3<f32> {
    let low = light * 12.92;
    let high = 1.055 * pow(light, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, light <= vec3<f32>(0.0031308));
}

fn nits_to_screen(nits: vec3<f32>) -> vec4<f32> {
    let bt709 = mat3x3<f32>(
        vec3<f32>(1.6605, -0.1246, -0.0182),
        vec3<f32>(-0.5876, 1.1329, -0.1006),
        vec3<f32>(-0.0728, -0.0083, 1.1187),
    ) * nits;
    let level = max(bt709, vec3<f32>(0.0)) / PAPER_WHITE;
    let brightest = max(level.r, max(level.g, level.b));
    var light = level;
    if brightest > KNEE {
        light = level * (squeeze(brightest) / brightest);
    }
    let shown = clamp(light, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(to_screen_signal(shown), 1.0);
}

@fragment
fn pq(in: Corner) -> @location(0) vec4<f32> {
    let signal = read(in.at).rgb;
    return coloured(nits_to_screen(pq_to_nits(signal)));
}

@fragment
fn hlg(in: Corner) -> @location(0) vec4<f32> {
    let signal = read(in.at).rgb;
    return coloured(nits_to_screen(hlg_to_nits(signal)));
}

// ---- Colours (#68) ----
//
// The last thing done to every pixel, on the screen's signal: each of red,
// green and blue becomes a weighted sum of the three plus a constant, cut
// off at black and at white. The numbers are worked out by the core
// (`recorder_core::edit::colours`), which holds every look and slider;
// for a picture that is left alone they change nothing.

struct Colours {
    red: vec4<f32>,
    green: vec4<f32>,
    blue: vec4<f32>,
}

@group(1) @binding(0) var<uniform> colours: Colours;

fn coloured(shown: vec4<f32>) -> vec4<f32> {
    let pixel = vec4<f32>(shown.rgb, 1.0);
    let made = vec3<f32>(dot(colours.red, pixel), dot(colours.green, pixel), dot(colours.blue, pixel));
    return vec4<f32>(clamp(made, vec3<f32>(0.0), vec3<f32>(1.0)), shown.a);
}

// ---- A text laid over the picture (#65) ----
//
// The text was drawn into a small picture of its own, bound here as
// `picture`: its colours already scaled by how solid each pixel is. This
// draws it over the frame, which blends it in. Places are shares of the
// viewport, which is the video's picture.

struct Laid {
    // Where the text's picture sits: left, top, width, height.
    place: vec4<f32>,
    // How far down it is moved, how large it is drawn (about its middle)
    // and how solid it is. The fourth is not used.
    motion: vec4<f32>,
}

@group(0) @binding(3) var<uniform> laid: Laid;

// A text covers the viewport whatever area of the picture is shown under
// it: it is not zoomed with the picture.
@fragment
fn text(in: Corner) -> @location(0) vec4<f32> {
    let middle = laid.place.xy + laid.place.zw / 2.0;
    let unmoved = (in.at - vec2<f32>(0.0, laid.motion.x) - middle) / laid.motion.y + middle;
    let at = (unmoved - laid.place.xy) / laid.place.zw;
    let colour = textureSampleLevel(picture, smooth_sampler, at, 0.0);
    let inside = all(at >= vec2<f32>(0.0)) && all(at <= vec2<f32>(1.0));
    return colour * laid.motion.z * f32(inside);
}
