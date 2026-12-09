pub const SCREEN_VERT_SRC: &str = r#"#version 300 es
precision highp float;

layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec2 a_uv;

uniform mat4 u_mvp;
out vec2 v_uv;

void main() {
    v_uv = a_uv;
    gl_Position = u_mvp * vec4(a_pos, 1.0);
}
"#;

pub const SCREEN_FRAG_SRC: &str = r#"#version 300 es
precision highp float;

in vec2 v_uv;
out vec4 frag_color;

uniform sampler2D u_tex;
uniform int u_has_tex;
uniform int u_swizzle_rb;
uniform int u_y_invert;
uniform vec3 u_accent;
uniform float u_aspect;

void main() {
    vec2 uv = v_uv;
    if (u_y_invert != 0) {
        uv.y = 1.0 - uv.y;
    }

    // Subtle thin bezel frame for crisp spatial separation
    float bx = 0.004 / max(u_aspect, 0.5);
    float by = 0.004;
    bool border = v_uv.x < bx || v_uv.x > (1.0 - bx) || v_uv.y < by || v_uv.y > (1.0 - by);
    if (border) {
        frag_color = vec4(u_accent * 0.55, 1.0);
        return;
    }

    if (u_has_tex != 0) {
        vec4 c = texture(u_tex, uv);
        if (u_swizzle_rb != 0) {
            c = c.bgra;
        }
        frag_color = vec4(c.rgb, 1.0);
    } else {
        // Clean placeholder gradient before first captured frame arrives
        float grad = mix(0.10, 0.18, 1.0 - v_uv.y);
        vec2 grid = abs(fract(v_uv * vec2(16.0, 9.0) - 0.5) - 0.5);
        float line = smoothstep(0.03, 0.0, min(grid.x, grid.y)) * 0.08;
        frag_color = vec4(vec3(grad) + u_accent * (0.12 + line), 1.0);
    }
}
"#;

pub const GRID_VERT_SRC: &str = r#"#version 300 es
precision highp float;

layout(location = 0) in vec3 a_pos;
uniform mat4 u_mvp;

void main() {
    gl_Position = u_mvp * vec4(a_pos, 1.0);
}
"#;

pub const GRID_FRAG_SRC: &str = r#"#version 300 es
precision highp float;

uniform vec4 u_color;
out vec4 frag_color;

void main() {
    frag_color = u_color;
}
"#;
