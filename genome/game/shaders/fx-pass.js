// Pass 3 WebGL2 shaders: soft luminous rings and particles in the water for births,
// deaths, bites, new species, feed taps, and custom water effects.
// Safe to change: ring sharpness, glow falloff, or add filled particle shapes.

export const VS_FX_PASS = `#version 300 es
precision highp float;
layout(location=0) in vec4 a_posRad; // x, y, radius, thickness (device px)
layout(location=1) in vec4 a_col;    // r, g, b, alpha

uniform vec2 u_res;
out vec2 v_uv;
flat out vec4 v_col;
flat out float v_thick;

void main() {
  vec2 q = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1)) * 2.0 - 1.0;
  float pad = a_posRad.z + a_posRad.w * 2.0 + 3.0;
  vec2 p = a_posRad.xy + q * pad;
  v_uv = q * pad / max(a_posRad.z, 1.0);
  v_col = a_col;
  v_thick = a_posRad.w / max(a_posRad.z, 1.0);
  vec2 ndc = p / u_res * 2.0 - 1.0;
  gl_Position = vec4(ndc.x, -ndc.y, 0.0, 1.0);
}`;

export const FS_FX_PASS = `#version 300 es
precision highp float;
in vec2 v_uv;
flat in vec4 v_col;
flat in float v_thick;
out vec4 outCol;

void main() {
  float d = length(v_uv);
  float ring = 1.0 - smoothstep(v_thick * 0.35, v_thick * 1.45, abs(d - 1.0));
  if (ring <= 0.002) discard;
  outCol = vec4(v_col.rgb, v_col.a * ring);
}`;
