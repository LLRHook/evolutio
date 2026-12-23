// Pass 2 WebGL2 shaders: Rheinberg illumination, luminous backlit tissue (leaves, shells,
// vacuoles, fins), size-faded eye/mouth detail, travelling organelles, radial water falloff
// with zero rectangular edges, sunlit oases, nutrient mist, and condenser lamp.
// Safe to change: tissue tints, rim glow strength, organelle size, or water field brightness.

export const VS_LIGHT_PASS = `#version 300 es
precision highp float;
void main() {
  vec2 q = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1)) * 4.0 - 1.0;
  gl_Position = vec4(q, 0.0, 1.0);
}`;

export const FS_LIGHT_PASS = `#version 300 es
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
uniform vec4 u_lamp;
uniform vec4 u_follow;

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

// Boosts colour purity so specimen tissues glow richly under every Rheinberg filter pair.
vec3 boostChroma(vec3 c, float amt) {
  float luma = dot(c, vec3(0.2126, 0.7152, 0.0722));
  return clamp(mix(vec3(luma), c, amt), 0.0, 1.25);
}

float lightReach(vec2 uv) {
  if (u_reducedMotion > 0.5) return clamp(u_light, 0.0, 1.0);
  float v = length((uv - 0.5) * vec2(u_res.x / max(u_res.y, 1.0), 1.0) * vec2(0.9, 1.05));
  return smoothstep(0.0, 1.0, u_light * 1.92 - (1.06 - v));
}

vec2 screenPxToWorldUv(vec2 px) {
  vec2 cssPx = vec2(px.x, u_res.y - px.y) / u_dpr;
  vec2 cssRes = u_res / u_dpr;
  vec2 wPos = u_cam + (cssPx - cssRes * 0.5) / u_zoom;
  return wPos / u_worldSize;
}

vec3 sampleFieldColor(vec2 uv, vec4 wf, float dishDist, float reach) {
  float aspect = u_res.x / max(u_res.y, 1.0);
  float v = length((uv - 0.5) * vec2(aspect, 1.0) * vec2(0.9, 1.05));
  float m = noise2(uv * vec2(aspect, 1.0) * 2.3 + 3.0) * 0.6
          + noise2(uv * vec2(aspect, 1.0) * 6.0 + 9.0) * 0.25;
  vec3 lit = mix(u_fieldCenter, u_fieldEdge, smoothstep(0.05, 0.96, v)) * (0.87 + 0.26 * m);

  // Sunlit oases, nutrient richness, and crowded waste fade smoothly outward with no rectangular box.
  float oasis = clamp(wf.r, 0.0, 1.0);
  float nutrient = clamp(wf.g, 0.0, 1.0);
  float waste = clamp(wf.b, 0.0, 1.0);
  lit *= (0.90 + 0.24 * oasis);
  lit += u_specCol * nutrient * 0.07;
  lit *= (1.0 - waste * 0.14);

  // Smooth elliptical falloff beyond the lively centre so light simply darkens into deep water.
  float outerDim = smoothstep(0.76, 1.48, dishDist);
  lit = mix(lit, u_fieldEdge * 0.62, outerDim * 0.72);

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
  float rPx,
  vec2 localPos,
  vec2 n,
  vec2 eyeGaze
) {
  if (kind < 0.5) return baseBody;
  if (kind < 1.5) {
    // Leaf: luminous backlit specimen jewel with deep translucent center and bright glowing edge.
    vec3 jewel = boostChroma(s, 1.65);
    vec3 core = mix(mix(through * 0.34, jewel * 0.56, 0.62), mix(jewel * 0.94, vec3(0.95, 1.0, 0.96), 0.14), 0.28 + 0.52 * glow);
    vec3 leafCol = core + jewel * (0.34 * glow * (0.55 + 0.65 * side) + 0.14 * h * h) + mix(jewel, vec3(1.0), 0.42) * org * 0.56;
    return mix(baseBody, leafCol, 0.92);
  }
  if (kind < 2.5) {
    float mouthLod = smoothstep(3.0, 8.0, rPx);
    return mix(baseBody, through * 0.36, 0.80 * mouthLod * smoothstep(0.42, 0.84, h));
  }
  if (kind < 3.5) {
    vec3 spine = through * 0.34 + mix(boostChroma(s, 1.25), vec3(1.0), 0.32) * (0.62 + 0.35 * glow);
    return mix(baseBody, spine, 0.82);
  }
  if (kind < 4.5) {
    vec3 fin = through * 0.68 + boostChroma(s, 1.3) * (0.28 + 0.44 * glow + 0.32 * side);
    return mix(baseBody, fin, 0.78);
  }
  if (kind < 5.5) {
    float eyeLod = smoothstep(3.2, 8.5, rPx);
    vec3 mote = mix(baseBody, s * 0.95 + vec3(0.08), 0.55);
    if (eyeLod < 0.01) return mote;
    float pd = length(n * e - eyeGaze * 0.20);
    vec3 eyeCol = mix(mix(s * 1.06, through * 0.12, smoothstep(0.76, 0.50, pd) * 0.45), vec3(0.03, 0.02, 0.03), smoothstep(0.50, 0.34, pd));
    eyeCol += vec3(1.0, 0.99, 0.97) * smoothstep(0.20, 0.06, length(n * e - vec2(-0.26, 0.30))) * 0.95;
    return mix(mote, eyeCol, eyeLod);
  }
  if (kind < 6.5) {
    float rib = 0.5 + 0.5 * sin(length((localPos - 0.5) * 6.0) * 18.0);
    return mix(baseBody, through * 0.24 + boostChroma(s, 1.2) * (0.34 + 0.20 * rib + 0.40 * glow), 0.86);
  }
  vec3 warm = hueShift(boostChroma(s, 1.45), -0.18);
  return mix(baseBody, through * 0.28 + warm * (0.48 + 0.42 * h * h + 0.28 * glow), 0.82);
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
  float dishDist = length((wuv - 0.5) * 2.0);
  float dishFalloff = 1.0 - smoothstep(0.65, 1.32, dishDist);
  vec4 wf = texture(u_field, clampedWuv) * dishFalloff;

  vec3 bg = sampleFieldColor(uv, wf, dishDist, reach);

  // Subtle suspended microscope dust and nutrient motes.
  vec2 worldPx = (wuv * u_worldSize) * 0.055;
  float speck = 0.0;
  vec2 g = worldPx;
  for (int i = 0; i < 2; i++) {
    vec2 c = floor(g);
    vec2 f = fract(g) - 0.5;
    vec2 j = vec2(hash21(c + float(i) * 7.0), hash21(c + 19.0)) - 0.5;
    float z = hash21(c + 5.0);
    float drift = u_reducedMotion > 0.5 ? 0.0 : sin(u_time * 0.4 + z * 12.0) * 0.05;
    speck += step(0.85 - wf.g * 0.12, z) * smoothstep(0.14 * z, 0.0, length(f - j * 0.6 - drift)) * 0.22;
    g = g * 0.47 + 11.3;
  }
  vec3 col = bg + mix(vec3(-0.30), u_specCol, lt) * speck * (0.34 + wf.g * 0.52) * (0.35 + 0.65 * dishFalloff);

  // Player press-and-hold condenser light beam.
  if (u_lamp.w > 0.001) {
    vec2 lampPx = vec2(u_lamp.x, u_res.y - u_lamp.y);
    float ld = length(px - lampPx) / max(u_lamp.z, 1.0);
    float beam = exp(-ld * ld * 2.2) * u_lamp.w;
    col += mix(vec3(0.06), u_specCol * 0.22 + vec3(0.08), lt) * beam;
  }

  if (b.x > 0.001) {
    vec2 n = (a.xy * 2.0 - 1.0) * vec2(1.0, -1.0);
    float h = a.z;
    vec3 s = hueShift(u_specCol, (a.w - 0.5) * 0.24);

    if (h <= 0.0005) {
      col += mix(vec3(-0.09), s * 0.13, lt) * b.x * b.x * b.x;
    } else {
      float e = sqrt(max(0.0, 1.0 - h * h));
      float rPx = max(lc.z * 128.0, 1.2);
      float aaWidth = clamp(1.45 / rPx, 0.018, 0.18);
      float edgeCov = 1.0 - smoothstep(1.0 - aaWidth, 1.0, e);

      vec2 L = normalize(vec2(-0.5, 0.85));
      float side = 0.5 + 0.5 * dot(normalize(n + 1e-4), L);
      vec3 through = sampleFieldColor(uv + n * 0.045 * h, wf, dishDist, reach);

      float kindA = floor(b.y * 7.0 + 0.5);
      float kindB = floor(b.z * 7.0 + 0.5);
      float kindMix = b.w;
      float cid = lc.w;

      float fine = smoothstep(3.2, 13.0, rPx);
      float org = 0.0;
      if (fine > 0.02 && kindB < 4.5) {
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
      vec3 baseBody = through * mix(0.95, 1.24, h * h)
                    + s * (0.06 + 0.48 * glow * (0.45 + 0.75 * side))
                    + s * org * 0.48;

      float gazeAngle = lc.x * 6.2831853;
      vec2 eyeGaze = vec2(cos(gazeAngle), -sin(gazeAngle));

      vec3 matA = shadeKind(kindA, baseBody, through, s, h, e, side, glow, org, rPx, lc.xy, n, eyeGaze);
      vec3 matB = abs(kindA - kindB) < 0.2
        ? matA
        : shadeKind(kindB, baseBody, through, s, h, e, side, glow, org, rPx, lc.xy, n, eyeGaze);
      vec3 body = mix(matA, matB, kindMix);

      // Soft glowing mote fallback when zoomed very far out so distant life stays calm and luminous.
      float detailScale = smoothstep(1.5, 4.8, rPx);
      vec3 softMote = through * 0.52 + boostChroma(s, 1.25) * (0.44 + 0.34 * h);
      body = mix(softMote, body, detailScale);

      float isEye = (kindB > 4.5 && kindB < 5.5) ? 1.0 : 0.0;
      if (isEye < 0.5) {
        vec3 fr = vec3(
          smoothstep(0.75, 0.92, e),
          rim,
          smoothstep(0.82, 0.96, e)
        ) * (1.0 - smoothstep(0.965, 1.0, e) * 0.5);
        body += s * fr * (0.38 + 0.56 * side) * detailScale;
      }

      body += vec3(1.0, 0.98, 0.95) * pow(max(0.0, dot(normalize(vec3(n, h + 0.12)), normalize(vec3(L * 0.95, 0.62)))), 58.0) * 0.36 * fine;

      vec3 dark = bg
        - vec3(0.42, 0.36, 0.355) * rim * (1.05 - 0.8 * side)
        - vec3(0.09, 0.075, 0.075) * glow
        + vec3(0.035) * h
        + vec3(0.16) * rim * side
        - vec3(0.14, 0.10, 0.10) * org;

      vec3 specimenCol = mix(dark, body, lt);
      vec3 outerEdgeCol = col + mix(vec3(-0.09), s * 0.13, lt);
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
    col = mix(col, mix(vec3(0.09, 0.19, 0.18), u_specCol, lt), ring * 0.54 * u_follow.w);
  }

  col += (hash21(px + mod(u_time, 10.0)) - 0.5) * 0.010;
  outCol = vec4(col, 1.0);
}`;
