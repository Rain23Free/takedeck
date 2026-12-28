#ifdef GL_ES
    // To avoid weird distortion issues when rendering text etc, we want highp if possible.
    // But apparently some devices don't support it, so we have to check first.
    #if defined(GL_FRAGMENT_PRECISION_HIGH) && GL_FRAGMENT_PRECISION_HIGH == 1
        precision highp float;
    #else
        precision mediump float;
    #endif
#endif

uniform sampler2D u_sampler;

#if NEW_SHADER_INTERFACE
    in vec4 v_rgba_in_gamma;
    in vec2 v_tc;
    out vec4 f_color;
    // a dirty hack applied to support webGL2
    #define gl_FragColor f_color
    #define texture2D texture
#else
    varying vec4 v_rgba_in_gamma;
    varying vec2 v_tc;
#endif

// -----------------------------------------------
// Adapted from
// https://www.shadertoy.com/view/llVGzG
// Originally presented in:
// Jimenez 2014, "Next Generation Post-Processing in Call of Duty"
//
// A good overview can be found in
// https://blog.demofox.org/2022/01/01/interleaved-gradient-noise-a-different-kind-of-low-discrepancy-sequence/
// via https://github.com/rerun-io/rerun/
float interleaved_gradient_noise(vec2 n) {
    float f = 0.06711056 * n.x + 0.00583715 * n.y;
    return fract(52.9829189 * fract(f));
}

vec3 dither_interleaved(vec3 rgb, float levels) {
    float noise = interleaved_gradient_noise(gl_FragCoord.xy);
    // scale down the noise slightly to ensure flat colors aren't getting dithered
    noise = (noise - 0.5) * 0.95;
    return rgb + noise / (levels - 1.0);
}

#if NEW_SHADER_INTERFACE
// TakeDeck: colour look of a picture (see takedeck.rs)
#ifdef GL_ES
    precision mediump sampler3D;
#endif
uniform int u_look;
uniform vec4 u_bcsg;   // brightness, contrast, saturation, 1/gamma
uniform vec4 u_misc;   // hue (rad), sharpen, LUT size, LUT amount
uniform vec3 u_shadow;
uniform vec3 u_mid;
uniform vec3 u_high;
uniform vec4 u_key;    // key colour, amount
uniform vec4 u_key2;   // softness, spill, on, luma key
uniform sampler3D u_lut;

vec3 to_ycc(vec3 c) {
    float y = dot(c, vec3(0.2126, 0.7152, 0.0722));
    return vec3(y, (c.b - y) / 1.8556, (c.r - y) / 1.5748);
}
vec3 to_rgb(vec3 y) {
    float r = y.x + 1.5748 * y.z;
    float b = y.x + 1.8556 * y.y;
    return vec3(r, (y.x - 0.2126 * r - 0.0722 * b) / 0.7152, b);
}

vec4 apply_look(vec4 t) {
    float a = t.a;
    vec3 c = a > 0.0 ? t.rgb / a : vec3(0.0);
    if (u_misc.y > 0.001) {
        vec2 px = 1.0 / vec2(textureSize(u_sampler, 0));
        vec3 blur = (texture(u_sampler, v_tc + vec2(px.x, 0.0)).rgb + texture(u_sampler, v_tc - vec2(px.x, 0.0)).rgb
                   + texture(u_sampler, v_tc + vec2(0.0, px.y)).rgb + texture(u_sampler, v_tc - vec2(0.0, px.y)).rgb) * 0.25;
        c = clamp(c + (t.rgb - blur) * u_misc.y, 0.0, 1.0);
    }
    // the key works on the untouched colours
    if (u_key2.z > 0.5) {
        vec3 y = to_ycc(c);
        vec2 k = to_ycc(u_key.rgb).yz;
        float th = u_key.a * 0.6;
        float d = distance(y.yz, k);
        a *= smoothstep(th, th + u_key2.x, d);
        float len = max(length(k), 0.001);
        float over = max(dot(y.yz, k / len), 0.0);
        y.yz -= k / len * over * u_key2.y;
        c = clamp(to_rgb(y), 0.0, 1.0);
    }
    if (u_key2.w > 0.001) {
        a *= smoothstep(u_key2.w, u_key2.w + 0.05, dot(c, vec3(0.2126, 0.7152, 0.0722)));
    }
    vec3 y = to_ycc(c);
    y.x = clamp((y.x - 0.5) * u_bcsg.y + 0.5 + u_bcsg.x, 0.0, 1.0);
    y.x = pow(y.x, u_bcsg.w);
    float cs = cos(u_misc.x);
    float sn = sin(u_misc.x);
    y.yz = mat2(cs, sn, -sn, cs) * y.yz * u_bcsg.z;
    c = clamp(to_rgb(y), 0.0, 1.0);
    float l = dot(c, vec3(0.2126, 0.7152, 0.0722));
    float ws = (1.0 - l) * (1.0 - l);
    float wh = l * l;
    c += (u_shadow * ws + u_mid * (1.0 - ws - wh) * 2.0 + u_high * wh) * 0.5;
    c = clamp(c, 0.0, 1.0);
    if (u_misc.z > 1.5) {
        vec3 q = (c * (u_misc.z - 1.0) + 0.5) / u_misc.z;
        c = mix(c, clamp(texture(u_lut, q).rgb, 0.0, 1.0), u_misc.w);
    }
    return vec4(c * a, a);
}
#endif

void main() {
    vec4 texture_in_gamma = texture2D(u_sampler, v_tc);
#if NEW_SHADER_INTERFACE
    if (u_look == 1) {
        texture_in_gamma = apply_look(texture_in_gamma);
    }
#endif

    // We multiply the colors in gamma space, because that's the only way to get text to look right.
    vec4 frag_color_gamma = v_rgba_in_gamma * texture_in_gamma;

    // Dither the float color down to eight bits to reduce banding.
    // This step is optional for egui backends.
#if DITHERING
    frag_color_gamma.rgb = dither_interleaved(frag_color_gamma.rgb, 256.);
#endif
    gl_FragColor = frag_color_gamma;
}
