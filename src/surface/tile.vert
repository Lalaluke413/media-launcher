in vec4 position_uv;
in vec4 color;
in vec4 bounds;
in vec2 fade;
uniform int pass;
uniform vec2 tile_size;
out vec2 uv;
out vec4 rgba;
out vec4 clip_rect;
out vec2 mask;

void main() {
    if (pass == 0) {
        // Directory-local y increases towards the bottom. Keep that order in
        // both offscreen targets and flip only at the final screen draw.
        gl_Position = vec4(2.0 * position_uv.xy / tile_size - 1.0, 0.0, 1.0);
        uv = position_uv.zw;
        rgba = color;
        clip_rect = bounds;
        mask = fade;
    } else {
        vec2 p = vec2(gl_VertexID == 1 ? 2.0 : 0.0, gl_VertexID == 2 ? 2.0 : 0.0);
        gl_Position = vec4(2.0 * p - 1.0, 0.0, 1.0);
        uv = pass == 1 ? p : vec2(p.x, 1.0 - p.y);
    }
}
