// Transitions (#71): two frames mixed into one.
//
// Both frames are already drawn at the size of the result and at normal
// brightness: `ending` is the frame of the part that ends at the cut,
// `starting` the frame of the part that starts there. `how.y` is how far
// the transition has come, from 0 (only the first) to 1 (only the
// second), and `how.x` which kind it is, in the order of the edit's
// kinds: 0 fade, 1 through black, 2 wipe, 3 slide.

@group(0) @binding(0) var ending: texture_2d<f32>;
@group(0) @binding(1) var starting: texture_2d<f32>;
@group(0) @binding(2) var smooth_sampler: sampler;

struct Mixed {
    how: vec4<f32>,
}
@group(0) @binding(3) var<uniform> mixed: Mixed;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
}

@vertex
fn corner(@builtin(vertex_index) index: u32) -> Corner {
    // (0,0), (2,0), (0,2): a triangle whose lower left half is the frame.
    let at = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: Corner;
    out.position = vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
    out.at = at;
    return out;
}

@fragment
fn transition(in: Corner) -> @location(0) vec4<f32> {
    let which = mixed.how.x;
    let progress = clamp(mixed.how.y, 0.0, 1.0);
    // A slide moves both frames to the left; every other kind leaves
    // them where they are.
    var ending_at = in.at;
    var starting_at = in.at;
    if which > 2.5 {
        ending_at.x = in.at.x + progress;
        starting_at.x = in.at.x - (1.0 - progress);
    }
    let ending_colour = textureSampleLevel(ending, smooth_sampler, ending_at, 0.0).rgb;
    let starting_colour = textureSampleLevel(starting, smooth_sampler, starting_at, 0.0).rgb;

    var colour: vec3<f32>;
    if which < 0.5 {
        // Fade: more and more of the frame that starts.
        colour = ending_colour + (starting_colour - ending_colour) * progress;
    } else if which < 1.5 {
        // Through black: the first is black by half way, and the second
        // comes up from there.
        colour = ending_colour * max(1.0 - 2.0 * progress, 0.0)
            + starting_colour * max(2.0 * progress - 1.0, 0.0);
    } else if which < 2.5 {
        // Wipe: the second is uncovered from the left edge.
        colour = select(ending_colour, starting_colour, in.at.x < progress);
    } else {
        // Slide: the second fills what the first has left on the right.
        colour = select(ending_colour, starting_colour, in.at.x >= 1.0 - progress);
    }
    return vec4<f32>(colour, 1.0);
}
