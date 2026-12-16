in vec2 uv;
in vec4 rgba;
in vec4 clip_rect;
in vec2 mask;
uniform sampler2D source;
uniform int pass;
uniform float weight;
out vec4 result;

vec3 linear_rgb(vec3 c) {
    return mix(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, lessThanEqual(c, vec3(0.04045)));
}
vec3 srgb(vec3 c) {
    return mix(1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, c * 12.92, lessThanEqual(c, vec3(0.0031308)));
}

void main() {
    if (pass == 0) {
        vec2 p = gl_FragCoord.xy;
        if (any(lessThan(p, clip_rect.xy)) || any(greaterThanEqual(p, clip_rect.zw))) discard;
        float coverage = texture(source, uv / vec2(textureSize(source, 0))).a;
        if (mask.x > 0.0) coverage *= clamp((mask.y - p.x) / mask.x, 0.0, 1.0);
        result = rgba * coverage;
    } else {
        vec4 c = texture(source, uv);
        // Convert straight color, then premultiply again. Alpha is linear.
        if (c.a == 0.0 || pass == 3) {
            result = c;
        } else if (pass == 1) {
            result = weight * vec4(linear_rgb(c.rgb / c.a) * c.a, c.a);
        } else {
            result = vec4(srgb(c.rgb / c.a) * c.a, c.a);
        }
    }
}
