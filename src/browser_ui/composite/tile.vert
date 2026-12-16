in vec4 position_uv;
in vec4 color;
in vec4 bounds;
uniform int pass;
uniform vec2 tile_size;
uniform vec2 origin;
out vec2 uv;
out vec4 rgba;
flat out vec4 clip_rect;

void main() {
    if (pass == 0) {
        // Directory-local y increases towards the bottom. Keep that order in
        // both offscreen targets and flip only at the final screen draw.
        gl_Position = vec4(2.0 * (position_uv.xy - origin) / tile_size - 1.0, 0.0, 1.0);
        uv = position_uv.zw;
        rgba = color;
        clip_rect = bounds - origin.xyxy;
    } else {
        vec2 p = vec2(gl_VertexID == 1 ? 2.0 : 0.0, gl_VertexID == 2 ? 2.0 : 0.0);
        gl_Position = vec4(2.0 * p - 1.0, 0.0, 1.0);
        uv = pass == 1 ? p : vec2(p.x, 1.0 - p.y);
    }
}
