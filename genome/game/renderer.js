// WebGL2 instanced two-pass Rheinberg microscope renderer for Vita creatures and water fields.
// Pass 1 renders tapered organic capsules into a 3-target G-buffer with depth overlap.
// Pass 2 applies Rheinberg illumination, anti-aliased refractive rims, seamless kind blending,
// moving organelles, directional eye pupils, sunlit water oases, nutrient haze, and subtle events.
// Safe to change: shader colours, lighting angle, organelle density, or event ripple appearance.

import { hexToRgb } from "./palette.js";

const MAX_CAPSULES = 32768;
const FLOATS_PER_CAPSULE = 12;
const MAX_EFFECTS = 128;

const VS_PASS1 = `#version 300 es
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
  float m = max(a_rr.x, a_rr.y) * 1.55 + 2.0;
  vec2 q = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1)) * 2.0 - 1.0;
  v_pos = (a + b) * 0.5 + u * q.x * (L * 0.5 + m) + n * q.y * m;
  v_ab = a_ab;
  v_rr = a_rr;
  v_km = a_km;
  vec2 ndc = v_pos / u_res * 2.0 - 1.0;
  gl_Position = vec4(ndc.x, -ndc.y, 0.0, 1.0);
}`;

const FS_PASS1 = `#version 300 es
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
  if (e > 1.52) discard;

  vec2 u = d2 > 0.25 ? normalize(d) : vec2(1.0, 0.0);
  float mr = max(v_rr.x, v_rr.y);
  vec2 local = vec2(dot(v_pos - a, u), dot(v_pos - a, vec2(-u.y, u.x))) / max(mr, 1.0) / 6.0 + 0.5;
  vec2 n = dist > 1e-4 ? q / dist : vec2(0.0);

  float cid = v_rr.w;
  float isEye = (v_km.y > 4.5 && v_km.y < 5.5) ? 1.0 : 0.0;
  float isMouthTip = (v_km.y > 1.5 && v_km.y < 2.5 && v_km.x > 1.5 && v_km.x < 2.5) ? 1.0 : 0.0;

  if (e > 1.0) {
    float halo = clamp((1.52 - e) / 0.52, 0.0, 1.0);
    outA = vec4(n * 0.5 + 0.5, 0.0, v_rr.z);
    outB = vec4(halo, 0.0, 0.0, 0.0);
    outG = vec4(clamp(local, 0.0, 1.0), clamp(r / 128.0, 0.0, 1.0), cid);
    gl_FragDepth = 0.90 + (e - 1.0) * 0.14;
    return;
  }

  float h = sqrt(max(0.0, 1.0 - e * e));
  float blend = smoothstep(0.16, 0.84, t);
  // For eyes, pack gaze angle into outG.x so the pupil looks along creature heading.
  if (isEye > 0.5) {
    local.x = fract(v_km.z / 6.2831853);
    local.y = clamp(v_km.w, 0.0, 1.0);
  }
  outA = vec4(n * e * 0.5 + 0.5, h, v_rr.z);
  outB = vec4(1.0, v_km.x / 7.0, v_km.y / 7.0, blend);
  outG = vec4(clamp(local, 0.0, 1.0), clamp(r / 128.0, 0.0, 1.0), cid);

  // Depth orders creatures cleanly while letting segments of the same creature fuse smoothly.
  float layerDepth = 0.84 - cid * 0.16 - h * min(r, 48.0) * 0.0022;
  if (isEye > 0.5) layerDepth -= 0.12;
  if (isMouthTip > 0.5) layerDepth -= 0.05;
  gl_FragDepth = clamp(layerDepth, 0.02, 0.89);
}`;

const VS_PASS2 = `#version 300 es
precision highp float;
void main() {
  vec2 q = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1)) * 4.0 - 1.0;
  gl_Position = vec4(q, 0.0, 1.0);
}`;

const FS_PASS2 = `#version 300 es
precision highp float;
uniform sampler2D u_A;
uniform sampler2D u_B;
uniform sampler2D u_G;
uniform sampler2D u_field;

uniform vec2 u_res;
uniform vec2 u_cam;
uniform float u_zoom;
uniform float u_dpr;
uniform vec2 u_worldSize;
uniform vec3 u_fieldCol;
uniform vec3 u_fieldCenter;
uniform vec3 u_fieldEdge;
uniform vec3 u_specCol;
uniform vec3 u_blankCenter;
uniform vec3 u_blankEdge;
uniform float u_light;
uniform float u_time;
uniform float u_reducedMotion;
uniform vec4 u_lamp; // xy in screen px, z = radius px, w = strength (0..1)
uniform vec4 u_follow; // xy in screen px, z = radius px, w = active (0..1)

out vec4 outCol;

float hash21(vec2 p) {
  p = fract(p * vec2(123.34, 345.45));
  p += dot(p, p + 34.345);
  return fract(p.x * p.y);
}

float noise2(vec2 p) {
  vec2 i = floor(p);
  vec2 f = fract(p);
  f = f * f * (3.0 - 2.0 * f);
  return mix(
    mix(hash21(i), hash21(i + vec2(1.0, 0.0)), f.x),
    mix(hash21(i + vec2(0.0, 1.0)), hash21(i + vec2(1.0, 1.0)), f.x),
    f.y
  );
}

vec3 hueShift(vec3 c, float a) {
  a *= 6.2831853;
  vec3 k = vec3(0.57735);
  return c * cos(a) + cross(k, c) * sin(a) + k * dot(k, c) * (1.0 - cos(a));
}

float lightReach(vec2 uv) {
  if (u_reducedMotion > 0.5) {
    return clamp(u_light, 0.0, 1.0);
  }
  float v = length((uv - 0.5) * vec2(u_res.x / max(u_res.y, 1.0), 1.0) * vec2(0.9, 1.05));
  return smoothstep(0.0, 1.0, u_light * 1.92 - (1.06 - v));
}

vec2 screenPxToWorldUv(vec2 px) {
  vec2 cssPx = vec2(px.x, u_res.y - px.y) / u_dpr;
  vec2 cssRes = u_res / u_dpr;
  vec2 wPos = u_cam + (cssPx - cssRes * 0.5) / u_zoom;
  return wPos / u_worldSize;
}

vec3 sampleFieldColor(vec2 uv, vec4 wf, float reach) {
  float aspect = u_res.x / max(u_res.y, 1.0);
  float v = length((uv - 0.5) * vec2(aspect, 1.0) * vec2(0.9, 1.05));
  float m = noise2(uv * vec2(aspect, 1.0) * 2.3 + 3.0) * 0.6
          + noise2(uv * vec2(aspect, 1.0) * 6.0 + 9.0) * 0.25;
  vec3 lit = mix(u_fieldCenter, u_fieldEdge, smoothstep(0.05, 0.96, v)) * (0.87 + 0.26 * m);

  // Subtle sunlit oases, nutrient richness, and crowded waste from the real simulation fields.
  float oasis = clamp(wf.r, 0.0, 1.0);
  float nutrient = clamp(wf.g, 0.0, 1.0);
  float waste = clamp(wf.b, 0.0, 1.0);
  lit *= (0.88 + 0.24 * oasis);
  lit += u_specCol * nutrient * 0.075;
  lit *= (1.0 - waste * 0.16);

  vec3 blank = mix(u_blankCenter, u_blankEdge, smoothstep(0.08, 1.0, v)) * (0.985 + 0.03 * m);
  return mix(blank, lit, reach);
}

vec3 shadeKind(
  float kind,
  vec3 baseBody,
  vec3 through,
  vec3 s,
  float h,
  float e,
  float side,
  float glow,
  float org,
  vec2 localPos,
  vec2 n,
  vec2 eyeGaze
) {
  if (kind < 0.5) {
    return baseBody;
  }
  if (kind < 1.5) {
    // Leaf: translucent photosynthetic frond tinted toward specimen colour.
    vec3 leafCol = s * s * (0.38 + 0.36 * glow + 0.44 * org) + through * 0.14 + s * 0.10 * side;
    return mix(baseBody, leafCol, 0.86);
  }
  if (kind < 2.5) {
    // Mouth: delicate wine-tinted oral hollow with luminous lip.
    return mix(baseBody, through * 0.42, 0.78 * smoothstep(0.45, 0.86, h));
  }
  if (kind < 3.5) {
    // Spike: crisp translucent crystalline spine.
    return mix(baseBody, through * 0.48 + mix(s, vec3(1.0), 0.25) * (0.58 + 0.34 * glow), 0.78);
  }
  if (kind < 4.5) {
    // Tail: luminous translucent swimming fin.
    return mix(baseBody, through * 0.76 + s * (0.24 + 0.46 * glow + 0.34 * side), 0.72);
  }
  if (kind < 5.5) {
    // Eye: nestled ocellus with luminous iris ring, directional dark pupil, and crisp catchlight.
    vec2 pupilCenter = eyeGaze * 0.22;
    float pd = length(n * e - pupilCenter);
    float iris = smoothstep(0.76, 0.52, pd);
    float pupil = smoothstep(0.50, 0.36, pd);
    vec3 eyeCol = mix(s * 1.04, through * 0.12, iris * 0.45);
    eyeCol = mix(eyeCol, vec3(0.03, 0.02, 0.03), pupil);
    float glint = smoothstep(0.20, 0.06, length(n * e - vec2(-0.26, 0.30)));
    eyeCol += vec3(1.0, 0.99, 0.97) * glint * 0.95;
    return eyeCol;
  }
  if (kind < 6.5) {
    // Shell: ribbed refractive protective carapace.
    float rib = 0.5 + 0.5 * sin(length((localPos - 0.5) * 6.0) * 18.0);
    vec3 shellCol = s * s * (0.42 + 0.18 * rib + 0.32 * glow) + through * 0.16;
    return mix(baseBody, shellCol, 0.86);
  }
  // Store: swollen luminous energy vacuole.
  vec3 storeCol = baseBody + s * (0.18 + 0.26 * h * h) + vec3(0.10, 0.08, 0.04) * h;
  return storeCol;
}

void main() {
  vec2 px = gl_FragCoord.xy;
  vec2 uv = px / u_res;
  vec4 a = texture(u_A, uv);
  vec4 b = texture(u_B, uv);
  vec4 lc = texture(u_G, uv);

  float reach = lightReach(uv);
  float lt = smoothstep(0.22, 0.82, reach);

  vec2 wuv = screenPxToWorldUv(px);
  vec2 clampedWuv = clamp(wuv, vec2(0.002), vec2(0.998));
  float insideDish = step(0.0, wuv.x) * step(wuv.x, 1.0) * step(0.0, wuv.y) * step(wuv.y, 1.0);
  vec4 wf = texture(u_field, clampedWuv) * insideDish;

  vec3 bg = sampleFieldColor(uv, wf, reach);

  // Suspended microscope dust and nutrient specks drifting gently with camera space.
  vec2 worldPx = (wuv * u_worldSize) * 0.055;
  float speck = 0.0;
  vec2 g = worldPx;
  for (int i = 0; i < 2; i++) {
    vec2 c = floor(g);
    vec2 f = fract(g) - 0.5;
    vec2 j = vec2(hash21(c + float(i) * 7.0), hash21(c + 19.0)) - 0.5;
    float z = hash21(c + 5.0);
    float drift = u_reducedMotion > 0.5 ? 0.0 : sin(u_time * 0.4 + z * 12.0) * 0.05;
    speck += step(0.84 - wf.g * 0.14, z) * smoothstep(0.14 * z, 0.0, length(f - j * 0.6 - drift)) * 0.24;
    g = g * 0.47 + 11.3;
  }
  vec3 col = bg + mix(vec3(-0.32), u_specCol, lt) * speck * (0.36 + wf.g * 0.55);

  // Player press-and-hold condenser light spotlight in the water.
  if (u_lamp.w > 0.001) {
    vec2 lampPx = vec2(u_lamp.x, u_res.y - u_lamp.y);
    float ld = length(px - lampPx) / max(u_lamp.z, 1.0);
    float beam = exp(-ld * ld * 2.2) * u_lamp.w;
    col += mix(vec3(0.06), u_specCol * 0.22 + vec3(0.08), lt) * beam;
  }

  if (b.x > 0.001) {
    vec2 n = (a.xy * 2.0 - 1.0) * vec2(1.0, -1.0);
    float h = a.z;
    vec3 s = hueShift(u_specCol, (a.w - 0.5) * 0.28);

    if (h <= 0.0005) {
      // Soft optical diffraction halo outside the silhouette rim.
      col += mix(vec3(-0.09), s * 0.12, lt) * b.x * b.x * b.x;
    } else {
      float e = sqrt(max(0.0, 1.0 - h * h));
      float rPx = max(lc.z * 128.0, 1.2);
      // Pixel-accurate analytical anti-aliasing right along the silhouette rim!
      float aaWidth = clamp(1.45 / rPx, 0.018, 0.16);
      float edgeCov = 1.0 - smoothstep(1.0 - aaWidth, 1.0, e);

      vec2 L = normalize(vec2(-0.5, 0.85));
      float side = 0.5 + 0.5 * dot(normalize(n + 1e-4), L);
      vec3 through = sampleFieldColor(uv + n * 0.045 * h, wf, reach);

      float kindA = floor(b.y * 7.0 + 0.5);
      float kindB = floor(b.z * 7.0 + 0.5);
      float kindMix = b.w;
      float cid = lc.w;

      // Organelles live in body-local coordinates so they travel naturally with each creature.
      float fine = smoothstep(3.0, 13.0, rPx);
      float org = 0.0;
      if (fine > 0.01 && kindB < 4.5) {
        vec2 o2 = (lc.xy - 0.5) * 6.0 * 2.1 + cid * 40.0;
        for (int oy = -1; oy <= 1; oy++) {
          for (int ox = -1; ox <= 1; ox++) {
            vec2 cell = floor(o2) + vec2(float(ox), float(oy));
            float z = hash21(cell + cid * 13.0);
            vec2 j = vec2(hash21(cell + 3.1), hash21(cell + 7.7));
            float d = length(o2 - cell - j);
            float q = 0.12 + 0.23 * z;
            org = max(org, (1.0 - smoothstep(q * 0.55, q, d)) * step(0.38, z) * (0.35 + 0.65 * z));
          }
        }
        org *= fine * smoothstep(0.12, 0.5, h);
      }

      float glow = pow(e, 2.5);
      float rim = smoothstep(0.78, 0.93, e) * (1.0 - smoothstep(0.955, 1.0, e) * 0.5);

      vec3 baseBody = through * mix(0.95, 1.22, h * h)
                    + s * (0.05 + 0.45 * glow * (0.45 + 0.75 * side))
                    + s * org * 0.48;

      float gazeAngle = lc.x * 6.2831853;
      vec2 eyeGaze = vec2(cos(gazeAngle), -sin(gazeAngle));

      vec3 matA = shadeKind(kindA, baseBody, through, s, h, e, side, glow, org, lc.xy, n, eyeGaze);
      vec3 matB = abs(kindA - kindB) < 0.2
        ? matA
        : shadeKind(kindB, baseBody, through, s, h, e, side, glow, org, lc.xy, n, eyeGaze);
      vec3 body = mix(matA, matB, kindMix);

      // Subtle chromatic fringe along refractive edges (skip on eye pupils).
      float isEye = (kindB > 4.5 && kindB < 5.5) ? 1.0 : 0.0;
      if (isEye < 0.5) {
        vec3 fr = vec3(
          smoothstep(0.75, 0.92, e),
          rim,
          smoothstep(0.82, 0.96, e)
        ) * (1.0 - smoothstep(0.965, 1.0, e) * 0.5);
        body += s * fr * (0.38 + 0.56 * side);
      }

      // Wet specular sheen.
      body += vec3(1.0, 0.98, 0.95) * pow(max(0.0, dot(normalize(vec3(n, h + 0.12)), normalize(vec3(L * 0.95, 0.62)))), 58.0) * 0.36 * fine;

      // Blank brightfield microscope look (before first light).
      vec3 dark = bg
        - vec3(0.42, 0.36, 0.355) * rim * (1.05 - 0.8 * side)
        - vec3(0.09, 0.075, 0.075) * glow
        + vec3(0.035) * h
        + vec3(0.16) * rim * side
        - vec3(0.14, 0.10, 0.10) * org;

      vec3 specimenCol = mix(dark, body, lt);
      vec3 outerEdgeCol = col + mix(vec3(-0.09), s * 0.12, lt);
      col = mix(outerEdgeCol, specimenCol, edgeCov);
    }
  }

  // Subtle focus ring around the followed creature.
  if (u_follow.w > 0.001) {
    vec2 fPx = vec2(u_follow.x, u_res.y - u_follow.y);
    float fd = length(px - fPx);
    float pulse = u_reducedMotion > 0.5 ? 0.0 : sin(u_time * 2.4) * 2.5 * u_dpr;
    float ringR = u_follow.z + pulse;
    float ring = smoothstep(2.2 * u_dpr, 0.6 * u_dpr, abs(fd - ringR));
    col = mix(col, mix(vec3(0.09, 0.19, 0.18), u_specCol, lt), ring * 0.52 * u_follow.w);
  }

  // Faint optical grain to prevent 8-bit banding on gradients.
  col += (hash21(px + mod(u_time, 10.0)) - 0.5) * 0.011;
  outCol = vec4(col, 1.0);
}`;

const VS_FX = `#version 300 es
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

const FS_FX = `#version 300 es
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

function compileShader(gl, type, src) {
  const shader = gl.createShader(type);
  gl.shaderSource(shader, src);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    throw new Error("WebGL2 shader compile failed: " + gl.getShaderInfoLog(shader));
  }
  return shader;
}

function createProgram(gl, vsSrc, fsSrc) {
  const prog = gl.createProgram();
  gl.attachShader(prog, compileShader(gl, gl.VERTEX_SHADER, vsSrc));
  gl.attachShader(prog, compileShader(gl, gl.FRAGMENT_SHADER, fsSrc));
  gl.linkProgram(prog);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    throw new Error("WebGL2 program link failed: " + gl.getProgramInfoLog(prog));
  }
  return prog;
}

export class WorldRenderer {
  constructor(canvas, { trial = false } = {}) {
    this.canvas = canvas;
    this.trial = trial;
    const gl = canvas.getContext("webgl2", {
      antialias: false,
      alpha: false,
      depth: false,
      preserveDrawingBuffer: true,
      powerPreference: "high-performance",
    });
    if (!gl) {
      throw new Error("WebGL2 is not available in this browser.");
    }
    this.gl = gl;
    this.dpr = 1;
    this.width = 1;
    this.height = 1;

    this.p1 = createProgram(gl, VS_PASS1, FS_PASS1);
    this.p2 = createProgram(gl, VS_PASS2, FS_PASS2);
    this.pFx = createProgram(gl, VS_FX, FS_FX);

    this.u1Res = gl.getUniformLocation(this.p1, "u_res");
    this.u2 = {};
    for (const name of [
      "u_A", "u_B", "u_G", "u_field",
      "u_res", "u_cam", "u_zoom", "u_dpr", "u_worldSize",
      "u_fieldCol", "u_fieldCenter", "u_fieldEdge", "u_specCol",
      "u_blankCenter", "u_blankEdge",
      "u_light", "u_time", "u_reducedMotion", "u_lamp", "u_follow",
    ]) {
      this.u2[name] = gl.getUniformLocation(this.p2, name);
    }
    this.uFxRes = gl.getUniformLocation(this.pFx, "u_res");

    this.capsuleBuf = new Float32Array(MAX_CAPSULES * FLOATS_PER_CAPSULE);
    this.capsuleCount = 0;
    this.vb = gl.createBuffer();
    this.vao = gl.createVertexArray();
    gl.bindVertexArray(this.vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.vb);
    gl.bufferData(gl.ARRAY_BUFFER, this.capsuleBuf.byteLength, gl.DYNAMIC_DRAW);
    for (let loc = 0; loc < 3; loc++) {
      gl.enableVertexAttribArray(loc);
      gl.vertexAttribPointer(loc, 4, gl.FLOAT, false, FLOATS_PER_CAPSULE * 4, loc * 16);
      gl.vertexAttribDivisor(loc, 1);
    }
    gl.bindVertexArray(null);

    this.fxBuf = new Float32Array(MAX_EFFECTS * 8);
    this.fxVb = gl.createBuffer();
    this.fxVao = gl.createVertexArray();
    gl.bindVertexArray(this.fxVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.fxVb);
    gl.bufferData(gl.ARRAY_BUFFER, this.fxBuf.byteLength, gl.DYNAMIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 4, gl.FLOAT, false, 32, 0);
    gl.vertexAttribDivisor(0, 1);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 4, gl.FLOAT, false, 32, 16);
    gl.vertexAttribDivisor(1, 1);
    gl.bindVertexArray(null);

    this.effects = [];
    this.textures = [];
    this.fbo = null;
    this.depthRb = null;

    this.fieldTex = gl.createTexture();
    this.fieldW = 0;
    this.fieldH = 0;
    this.fieldBytes = null;
    this.fieldTick = 0;

    // Scratch arrays reused across frames to keep GC at zero.
    this._hasChild = new Uint8Array(MAX_CAPSULES);

    this.palette = {
      field: hexToRgb("#5B1033"),
      fieldCenter: hexToRgb("#6E1640"),
      fieldEdge: hexToRgb("#3C0820"),
      specimen: hexToRgb("#B9F3DA"),
      blankCenter: hexToRgb("#F1F5F4"),
      blankEdge: hexToRgb("#D9E2E0"),
    };

    this.resize(canvas.clientWidth || window.innerWidth, canvas.clientHeight || window.innerHeight);
  }

  getRendererInfo() {
    const gl = this.gl;
    const ext = gl.getExtension("WEBGL_debug_renderer_info");
    const renderer = ext
      ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL)
      : gl.getParameter(gl.RENDERER);
    const vendor = ext
      ? gl.getParameter(ext.UNMASKED_VENDOR_WEBGL)
      : gl.getParameter(gl.VENDOR);
    return { renderer: String(renderer || "unknown"), vendor: String(vendor || "unknown") };
  }

  setPalette(filter, blank) {
    if (filter) {
      this.palette.field = hexToRgb(filter.field);
      this.palette.fieldCenter = hexToRgb(filter.fieldCenter || filter.field);
      this.palette.fieldEdge = hexToRgb(filter.fieldEdge || filter.field);
      this.palette.specimen = hexToRgb(filter.specimen);
    }
    if (blank) {
      this.palette.blankCenter = hexToRgb(blank.fieldCenter || blank.field);
      this.palette.blankEdge = hexToRgb(blank.fieldEdge || blank.field);
    }
  }

  resize(cssW, cssH) {
    const gl = this.gl;
    this.dpr = this.trial ? 1 : Math.min(window.devicePixelRatio || 1, 2);
    this.width = Math.max(1, Math.round(cssW));
    this.height = Math.max(1, Math.round(cssH));
    const pw = Math.max(1, Math.round(this.width * this.dpr));
    const ph = Math.max(1, Math.round(this.height * this.dpr));
    if (this.canvas.width === pw && this.canvas.height === ph && this.fbo) return;
    this.canvas.width = pw;
    this.canvas.height = ph;

    for (const t of this.textures) gl.deleteTexture(t);
    if (this.fbo) gl.deleteFramebuffer(this.fbo);
    if (this.depthRb) gl.deleteRenderbuffer(this.depthRb);

    this.textures = [0, 1, 2].map(() => {
      const tex = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, pw, ph);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      return tex;
    });

    this.fbo = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.fbo);
    this.textures.forEach((t, i) =>
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0 + i, gl.TEXTURE_2D, t, 0),
    );

    this.depthRb = gl.createRenderbuffer();
    gl.bindRenderbuffer(gl.RENDERBUFFER, this.depthRb);
    gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, pw, ph);
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, this.depthRb);
    gl.drawBuffers([gl.COLOR_ATTACHMENT0, gl.COLOR_ATTACHMENT1, gl.COLOR_ATTACHMENT2]);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  addEffect(type, wx, wy, nowMs) {
    if (this.effects.length >= MAX_EFFECTS) {
      this.effects.shift();
    }
    this.effects.push({ type, x: wx, y: wy, start: nowMs });
  }

  _uploadFields(world) {
    const light = world.field("light");
    const nutrient = world.field("nutrient");
    const waste = world.field("waste");
    if (!light || !nutrient || !waste) return;

    const w = light.width;
    const h = light.height;
    const len = w * h;
    if (!this.fieldBytes || this.fieldW !== w || this.fieldH !== h) {
      this.fieldW = w;
      this.fieldH = h;
      this.fieldBytes = new Uint8Array(len * 4);
    }

    const out = this.fieldBytes;
    const ld = light.data;
    const nd = nutrient.data;
    const wd = waste.data;
    for (let i = 0; i < len; i++) {
      const o = i * 4;
      out[o] = Math.min(255, Math.max(0, (ld[i] * 170) | 0));
      out[o + 1] = Math.min(255, Math.max(0, (nd[i] * 210) | 0));
      out[o + 2] = Math.min(255, Math.max(0, (wd[i] * 220) | 0));
      out[o + 3] = 255;
    }

    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, this.fieldTex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, out);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  }

  _pushCapsule(ax, ay, bx, by, ra, rb, hue, cid, kindA, kindB, flexOrAngle, energy) {
    if (this.capsuleCount >= MAX_CAPSULES) return;
    const o = this.capsuleCount * FLOATS_PER_CAPSULE;
    const b = this.capsuleBuf;
    b[o] = ax;
    b[o + 1] = ay;
    b[o + 2] = bx;
    b[o + 3] = by;
    b[o + 4] = ra;
    b[o + 5] = rb;
    b[o + 6] = hue;
    b[o + 7] = cid;
    b[o + 8] = kindA;
    b[o + 9] = kindB;
    b[o + 10] = flexOrAngle;
    b[o + 11] = energy;
    this.capsuleCount++;
  }

  _buildCreatures(world, camera, timeSec, reducedMotion) {
    this.capsuleCount = 0;
    const segs = world.segments;
    const creatures = world.creatures;
    const count = creatures.count;
    if (!count || !segs || segs.length < 10) return;

    const totalSegs = (segs.length / 10) | 0;
    if (totalSegs > this._hasChild.length) {
      this._hasChild = new Uint8Array(totalSegs + 1024);
    }
    this._hasChild.fill(0, 0, totalSegs);
    for (let s = 0; s < totalSegs; s++) {
      const p = segs[s * 10 + 8] | 0;
      if (p >= 0 && p < totalSegs) this._hasChild[p] = 1;
    }

    const bounds = camera.visibleBounds(90);
    const ids = creatures.id;
    const cxs = creatures.x;
    const cys = creatures.y;
    const vxs = creatures.vx;
    const vys = creatures.vy;
    const firsts = creatures.firstSegment;
    const counts = creatures.segmentCount;

    const scale = camera.zoom * this.dpr;
    const halfW = this.width * 0.5 * this.dpr;
    const halfH = this.height * 0.5 * this.dpr;
    const camX = camera.x;
    const camY = camera.y;
    const toSx = (wx) => (wx - camX) * scale + halfW;
    const toSy = (wy) => (wy - camY) * scale + halfH;

    for (let ci = 0; ci < count; ci++) {
      const cx = cxs[ci];
      const cy = cys[ci];
      if (cx < bounds.minX || cx > bounds.maxX || cy < bounds.minY || cy > bounds.maxY) {
        continue;
      }

      const first = firsts[ci];
      const segCount = counts[ci];
      if (segCount === 0 || first + segCount > totalSegs) continue;

      const cidHash = ((ids[ci] * 2654435761) >>> 0) / 4294967296;
      const vx = vxs[ci];
      const vy = vys[ci];
      const speed = Math.hypot(vx, vy);

      // Compute forward heading from root angle, velocity, and anterior mouth/eye placement.
      const rOff = first * 10;
      const rootX = segs[rOff];
      const rootY = segs[rOff + 1];
      const rootR = segs[rOff + 2];
      const rootAngle = segs[rOff + 3];
      const rootHue = segs[rOff + 5];
      const rootEnergy = segs[rOff + 6];

      let hx = Math.cos(rootAngle);
      let hy = Math.sin(rootAngle);
      if (speed > 0.05) {
        const wv = Math.min(0.85, speed * 2.2);
        hx = hx * (1 - wv) + (vx / speed) * wv;
        hy = hy * (1 - wv) + (vy / speed) * wv;
      }
      // Bias heading toward anterior mouth/eyes when moving slowly.
      if (segCount > 1 && speed < 0.25) {
        let fx = 0;
        let fy = 0;
        for (let k = 1; k < segCount; k++) {
          const o = (first + k) * 10;
          const kd = segs[o + 4];
          if (kd === 2 || kd === 5) {
            fx += segs[o] - rootX;
            fy += segs[o + 1] - rootY;
          }
        }
        const fl = Math.hypot(fx, fy);
        if (fl > 0.5) {
          hx = hx * 0.4 + (fx / fl) * 0.6;
          hy = hy * 0.4 + (fy / fl) * 0.6;
        }
      }
      const hLen = Math.hypot(hx, hy) || 1;
      hx /= hLen;
      hy /= hLen;
      const headAngle = Math.atan2(hy, hx);

      // Single-segment living cell (including the founding cell at first light).
      if (segCount === 1) {
        const pulse = reducedMotion ? 1 : 1 + Math.sin(timeSec * 2.6 + cidHash * 12) * 0.025;
        const jitterX = reducedMotion ? 0 : Math.cos(timeSec * 1.9 + cidHash * 18) * 0.14;
        const jitterY = reducedMotion ? 0 : Math.sin(timeSec * 2.3 + cidHash * 27) * 0.14;
        const sr = rootR * pulse * scale;
        const sx = toSx(rootX + jitterX);
        const sy = toSy(rootY + jitterY);
        const stretch = Math.min(0.22, speed * 0.35);
        this._pushCapsule(
          sx - hx * sr * (0.04 + stretch),
          sy - hy * sr * (0.04 + stretch),
          sx + hx * sr * (0.04 + stretch),
          sy + hy * sr * (0.04 + stretch),
          sr * (0.98 - stretch * 0.12),
          sr * 1.0,
          rootHue,
          cidHash,
          0,
          0,
          0,
          rootEnergy,
        );
        // Subtle inner nucleus organelle visible on larger cells (such as first light).
        if (sr > 16 * this.dpr) {
          const nx = sx + sr * 0.21;
          const ny = sy - sr * 0.13;
          this._pushCapsule(
            nx - sr * 0.02,
            ny,
            nx + sr * 0.02,
            ny + sr * 0.01,
            sr * 0.31,
            sr * 0.30,
            rootHue,
            (cidHash + 0.02) % 1,
            1,
            1,
            0,
            rootEnergy,
          );
        }
        continue;
      }

      // Multi-segment organism: draw an elongated organic head/torso root, then shaped limbs.
      const rsx = toSx(rootX);
      const rsy = toSy(rootY);
      const rsr = rootR * scale;
      this._pushCapsule(
        rsx - hx * rsr * 0.22,
        rsy - hy * rsr * 0.22,
        rsx + hx * rsr * 0.26,
        rsy + hy * rsr * 0.26,
        rsr * 0.88,
        rsr * 0.98,
        rootHue,
        cidHash,
        0,
        0,
        0,
        rootEnergy,
      );

      for (let k = 1; k < segCount; k++) {
        const sIdx = first + k;
        const o = sIdx * 10;
        const wx = segs[o];
        const wy = segs[o + 1];
        const wr = segs[o + 2];
        const kind = Math.round(segs[o + 4]);
        const hue = segs[o + 5];
        const energy = segs[o + 6];
        const parentIdx = segs[o + 8] | 0;
        const flex = segs[o + 9];

        const pIdx = parentIdx >= first && parentIdx < first + segCount ? parentIdx : first;
        const po = pIdx * 10;
        const pwx = segs[po];
        const pwy = segs[po + 1];
        const pwr = segs[po + 2];
        const pKind = Math.round(segs[po + 4]);

        const ax = toSx(pwx);
        const ay = toSy(pwy);
        const bx = toSx(wx);
        const by = toSy(wy);
        const ar = pwr * scale;
        const br = wr * scale;

        const dx = bx - ax;
        const dy = by - ay;
        const dist = Math.hypot(dx, dy);
        const ux = dist > 0.01 ? dx / dist : hx;
        const uy = dist > 0.01 ? dy / dist : hy;
        const pxn = -uy;
        const pyn = ux;
        const isTip = this._hasChild[sIdx] === 0;

        if (kind === 5) {
          // Eye: clamp tightly onto parent body rim so it always nestles cleanly on the head/skin.
          const maxEyeDist = Math.min(dist * 0.54, ar * 0.64);
          const ex = ax + ux * maxEyeDist;
          const ey = ay + uy * maxEyeDist;
          const er = Math.max(2.0 * this.dpr, Math.min(br * 0.62, ar * 0.42));
          this._pushCapsule(
            ex,
            ey,
            ex + 0.1,
            ey,
            er,
            er,
            hue,
            cidHash,
            5,
            5,
            headAngle,
            energy,
          );
          continue;
        }

        if (kind === 2) {
          // Mouth: tapered anterior snout collar with delicate recessed oral opening at the front tip.
          const snoutX = ax + dx * 0.90;
          const snoutY = ay + dy * 0.90;
          this._pushCapsule(
            ax,
            ay,
            snoutX,
            snoutY,
            ar * 0.88,
            br * 0.76,
            hue,
            cidHash,
            pKind === 5 ? 0 : pKind,
            0,
            flex,
            energy,
          );
          const tipX = snoutX + ux * br * 0.34;
          const tipY = snoutY + uy * br * 0.34;
          this._pushCapsule(
            snoutX + ux * br * 0.10,
            snoutY + uy * br * 0.10,
            tipX,
            tipY,
            br * 0.35,
            br * 0.26,
            hue,
            cidHash,
            2,
            2,
            flex,
            energy,
          );
          continue;
        }

        if (kind === 4) {
          // Tail: smooth gently curving fin blade driven by live muscle flex without sharp kinks.
          const bend = Math.max(-0.7, Math.min(0.7, flex)) * (reducedMotion ? 0.12 : 0.28);
          const midX = bx + pxn * br * bend * 0.55;
          const midY = by + pyn * br * bend * 0.55;
          const finLen = br * (isTip ? 1.45 : 0.8);
          const tipX = midX + ux * finLen + pxn * br * bend * 1.15;
          const tipY = midY + uy * finLen + pyn * br * bend * 1.15;
          this._pushCapsule(
            ax,
            ay,
            midX,
            midY,
            ar * 0.70,
            br * 0.46,
            hue,
            cidHash,
            pKind === 5 ? 0 : pKind,
            4,
            flex,
            energy,
          );
          this._pushCapsule(
            midX,
            midY,
            tipX,
            tipY,
            br * 0.44,
            Math.max(0.8 * this.dpr, br * 0.08),
            hue + 0.03,
            cidHash,
            4,
            4,
            flex,
            energy,
          );
          continue;
        }

        if (kind === 3) {
          // Spike: slender translucent needle extending cleanly outward.
          const baseX = ax + ux * ar * 0.45;
          const baseY = ay + uy * ar * 0.45;
          const tipX = bx + ux * br * 1.1;
          const tipY = by + uy * br * 1.1;
          this._pushCapsule(
            baseX,
            baseY,
            tipX,
            tipY,
            br * 0.44,
            Math.max(0.75 * this.dpr, br * 0.07),
            hue + 0.05,
            cidHash,
            pKind === 5 ? 0 : pKind,
            3,
            flex,
            energy,
          );
          continue;
        }

        if (kind === 1) {
          // Leaf: organic frond seamlessly blending from parent radius into photosynthetic blade.
          const sway = (reducedMotion ? 0 : Math.sin(timeSec * 2.2 + cidHash * 15 + k) * 0.12) + flex * 0.14;
          const tipX = bx + ux * br * (isTip ? 0.40 : 0.14) + pxn * br * sway;
          const tipY = by + uy * br * (isTip ? 0.40 : 0.14) + pyn * br * sway;
          this._pushCapsule(
            ax,
            ay,
            tipX,
            tipY,
            ar * 0.92,
            br * (isTip ? 0.88 : 0.94),
            hue,
            cidHash,
            pKind === 5 ? 0 : pKind,
            1,
            flex,
            energy,
          );
          continue;
        }

        // Body (0), Shell (6), Store (7): smooth tangent-continuous organic torso/plate/vacuole link.
        const safeParentKind = pKind === 5 || pKind === 2 ? 0 : pKind;
        const endScale = kind === 6 ? 1.02 : kind === 7 ? 0.96 : isTip ? 0.82 : 0.92;
        const tipExtend = isTip && kind === 0 ? br * 0.24 : 0;
        this._pushCapsule(
          ax,
          ay,
          bx + ux * tipExtend,
          by + uy * tipExtend,
          ar * 0.92,
          br * endScale,
          hue,
          cidHash,
          safeParentKind,
          kind,
          flex,
          energy,
        );
      }
    }
  }

  _drawEffects(camera, nowMs, lightVal, reducedMotion) {
    if (this.effects.length === 0) return;
    const gl = this.gl;
    const spec = this.palette.specimen;
    let count = 0;
    const alive = [];

    for (const fx of this.effects) {
      const age = nowMs - fx.start;
      const dur =
        fx.type === "species" ? 950 : fx.type === "death" ? 680 : fx.type === "kill" ? 380 : 560;
      if (age >= dur) continue;
      alive.push(fx);

      const t = age / dur;
      const ease = 1 - Math.pow(1 - t, 3);
      const sp = camera.worldToScreen(fx.x, fx.y);
      const sx = sp.x * this.dpr;
      const sy = sp.y * this.dpr;
      const baseScale = camera.zoom * this.dpr;

      let radius = (8 + 20 * ease) * baseScale;
      let thick = 1.6 * this.dpr;
      let r = spec[0];
      let g = spec[1];
      let b = spec[2];
      let alpha = (1 - t) * (reducedMotion ? 0.26 : 0.48) * Math.max(0.35, lightVal);

      if (fx.type === "kill") {
        radius = (5 + 15 * ease) * baseScale;
        r = 1.0;
        g = 0.85;
        b = 0.62;
        alpha = (1 - t) * 0.65;
      } else if (fx.type === "death") {
        radius = (6 + 14 * ease) * baseScale;
        alpha = (1 - t) * 0.28;
      } else if (fx.type === "species") {
        radius = (10 + 36 * ease) * baseScale;
        thick = 2.0 * this.dpr;
        alpha = (1 - t) * 0.62;
      } else if (fx.type === "feed") {
        radius = (10 + 26 * ease) * baseScale;
        alpha = (1 - t) * 0.42;
      }

      const o = count * 8;
      this.fxBuf[o] = sx;
      this.fxBuf[o + 1] = sy;
      this.fxBuf[o + 2] = Math.max(4, radius);
      this.fxBuf[o + 3] = thick;
      this.fxBuf[o + 4] = r;
      this.fxBuf[o + 5] = g;
      this.fxBuf[o + 6] = b;
      this.fxBuf[o + 7] = alpha;
      count++;
      if (count >= MAX_EFFECTS) break;
    }
    this.effects = alive;
    if (!count) return;

    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.useProgram(this.pFx);
    gl.uniform2f(this.uFxRes, this.canvas.width, this.canvas.height);
    gl.bindVertexArray(this.fxVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.fxVb);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, this.fxBuf, 0, count * 8);
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, count);
    gl.disable(gl.BLEND);
  }

  render(world, camera, state) {
    const gl = this.gl;
    const nowMs = state.nowMs;
    const timeSec = nowMs * 0.001;
    const reducedMotion = Boolean(state.reducedMotion);

    this.fieldTick++;
    if (!this.fieldBytes || this.fieldTick % 4 === 0) {
      this._uploadFields(world);
    }

    this._buildCreatures(world, camera, timeSec, reducedMotion);

    // Pass 1: Geometry G-buffer
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.fbo);
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LESS);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

    if (this.capsuleCount > 0) {
      gl.useProgram(this.p1);
      gl.uniform2f(this.u1Res, this.canvas.width, this.canvas.height);
      gl.bindVertexArray(this.vao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.vb);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, this.capsuleBuf, 0, this.capsuleCount * FLOATS_PER_CAPSULE);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, this.capsuleCount);
    }

    // Pass 2: Rheinberg Illumination
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.disable(gl.DEPTH_TEST);
    gl.useProgram(this.p2);

    for (let i = 0; i < 3; i++) {
      gl.activeTexture(gl.TEXTURE0 + i);
      gl.bindTexture(gl.TEXTURE_2D, this.textures[i]);
    }
    gl.activeTexture(gl.TEXTURE3);
    gl.bindTexture(gl.TEXTURE_2D, this.fieldTex);

    const u = this.u2;
    gl.uniform1i(u.u_A, 0);
    gl.uniform1i(u.u_B, 1);
    gl.uniform1i(u.u_G, 2);
    gl.uniform1i(u.u_field, 3);

    gl.uniform2f(u.u_res, this.canvas.width, this.canvas.height);
    gl.uniform2f(u.u_cam, camera.x, camera.y);
    gl.uniform1f(u.u_zoom, camera.zoom);
    gl.uniform1f(u.u_dpr, this.dpr);
    gl.uniform2f(u.u_worldSize, camera.worldWidth, camera.worldHeight);

    gl.uniform3fv(u.u_fieldCol, this.palette.field);
    gl.uniform3fv(u.u_fieldCenter, this.palette.fieldCenter);
    gl.uniform3fv(u.u_fieldEdge, this.palette.fieldEdge);
    gl.uniform3fv(u.u_specCol, this.palette.specimen);
    gl.uniform3fv(u.u_blankCenter, this.palette.blankCenter);
    gl.uniform3fv(u.u_blankEdge, this.palette.blankEdge);

    gl.uniform1f(u.u_light, state.light);
    gl.uniform1f(u.u_time, timeSec);
    gl.uniform1f(u.u_reducedMotion, reducedMotion ? 1.0 : 0.0);

    const lamp = state.lamp;
    if (lamp && lamp.active) {
      const lp = camera.worldToScreen(lamp.x, lamp.y);
      gl.uniform4f(u.u_lamp, lp.x * this.dpr, lp.y * this.dpr, 95 * this.dpr, lamp.strength);
    } else {
      gl.uniform4f(u.u_lamp, 0, 0, 1, 0);
    }

    const follow = state.followMarker;
    if (follow && follow.active) {
      const fp = camera.worldToScreen(follow.x, follow.y);
      gl.uniform4f(u.u_follow, fp.x * this.dpr, fp.y * this.dpr, follow.radiusPx * this.dpr, 1.0);
    } else {
      gl.uniform4f(u.u_follow, 0, 0, 1, 0);
    }

    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);

    // Subtle event ripples
    this._drawEffects(camera, nowMs, state.light, reducedMotion);
  }
}
