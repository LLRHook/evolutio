// Pass 1 WebGL2 shaders: draws each tapered body link as a depth-buffered 3D capsule into
// three G-buffer textures (normal/height/hue, material kinds/blend, body-local coords/radius/id).
// Safe to change: depth layering offsets or halo width (`1.52`).

export const VS_BODY_PASS = `#version 300 es
precision highp float;
layout(location=0) in vec4 a_ab;
layout(location=1) in vec4 a_rr;
layout(location=2) in vec4 a_km;

uniform vec2 u_res;

out vec2 v_pos;
flat out vec4 v_ab;
flat out vec4 v_rr;
flat out vec4 v_km;

void main() {
  vec2 a = a_ab.xy;
  vec2 b = a_ab.zw;
  vec2 d = b - a;
  float L = length(d);
  vec2 u = L > 0.001 ? d / L : vec2(1.0, 0.0);
  vec2 n = vec2(-u.y, u.x);
  float m = max(a_rr.x, a_rr.y) * 1.52 + 2.0;
  vec2 q = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1)) * 2.0 - 1.0;
  v_pos = (a + b) * 0.5 + u * q.x * (L * 0.5 + m) + n * q.y * m;
  v_ab = a_ab;
  v_rr = a_rr;
  v_km = a_km;
  vec2 ndc = v_pos / u_res * 2.0 - 1.0;
  gl_Position = vec4(ndc.x, -ndc.y, 0.0, 1.0);
}`;

export const FS_BODY_PASS = `#version 300 es
precision highp float;
in vec2 v_pos;
flat in vec4 v_ab;
flat in vec4 v_rr;
flat in vec4 v_km;

layout(location=0) out vec4 outA;
layout(location=1) out vec4 outB;
layout(location=2) out vec4 outG;

void main() {
  vec2 a = v_ab.xy;
  vec2 b = v_ab.zw;
  vec2 d = b - a;
  float d2 = dot(d, d);
  float t = d2 > 1e-4 ? clamp(dot(v_pos - a, d) / d2, 0.0, 1.0) : 0.0;
  float r = max(mix(v_rr.x, v_rr.y, t), 0.75);
  vec2 c = a + d * t;
  vec2 q = v_pos - c;
  float dist = length(q);
  float e = dist / r;
  if (e > 1.50) discard;

  vec2 u = d2 > 0.25 ? normalize(d) : vec2(1.0, 0.0);
  float mr = max(v_rr.x, v_rr.y);
  vec2 local = vec2(dot(v_pos - a, u), dot(v_pos - a, vec2(-u.y, u.x))) / max(mr, 1.0) / 6.0 + 0.5;
  vec2 n = dist > 1e-4 ? q / dist : vec2(0.0);

  float cid = v_rr.w;
  float isEye = (v_km.y > 4.5 && v_km.y < 5.5) ? 1.0 : 0.0;
  float isMouthTip = (v_km.y > 1.5 && v_km.y < 2.5 && v_km.x > 1.5 && v_km.x < 2.5) ? 1.0 : 0.0;

  if (e > 1.0) {
    float halo = clamp((1.50 - e) / 0.50, 0.0, 1.0);
    outA = vec4(n * 0.5 + 0.5, 0.0, v_rr.z);
    outB = vec4(halo, 0.0, 0.0, 0.0);
    outG = vec4(clamp(local, 0.0, 1.0), clamp(r / 128.0, 0.0, 1.0), cid);
    gl_FragDepth = 0.90 + (e - 1.0) * 0.14;
    return;
  }

  float h = sqrt(max(0.0, 1.0 - e * e));
  float blend = smoothstep(0.14, 0.86, t);
  if (isEye > 0.5) {
    local.x = fract(v_km.z / 6.2831853);
    local.y = clamp(v_km.w, 0.0, 1.0);
  }
  outA = vec4(n * e * 0.5 + 0.5, h, v_rr.z);
  outB = vec4(1.0, v_km.x / 7.0, v_km.y / 7.0, blend);
  outG = vec4(clamp(local, 0.0, 1.0), clamp(r / 128.0, 0.0, 1.0), cid);

  float layerDepth = 0.84 - cid * 0.16 - h * min(r, 56.0) * 0.0024;
  if (isEye > 0.5) layerDepth -= 0.11;
  if (isMouthTip > 0.5) layerDepth -= 0.05;
  gl_FragDepth = clamp(layerDepth, 0.02, 0.89);
}`;
