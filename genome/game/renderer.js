// WebGL2 instanced three-pass renderer coordinator.
// Wires shaders/body-pass.js, shaders/light-pass.js, shaders/fx-pass.js, body-geometry.js,
// and effects.js, plus square portrait capture for the lineage tree.
// Safe to change: field upload cadence or portrait size. Edit shaders in game/shaders/.

import { hexToRgb } from "./colors.js";
import { BodyGeometryBuilder, FLOATS_PER_CAPSULE } from "./body-geometry.js";
import { WaterEffects } from "./effects.js";
import { createInstancedVao, createProgram } from "./shaders/gl-helpers.js";
import { VS_BODY_PASS, FS_BODY_PASS } from "./shaders/body-pass.js";
import { VS_LIGHT_PASS, FS_LIGHT_PASS } from "./shaders/light-pass.js";
import { VS_FX_PASS, FS_FX_PASS } from "./shaders/fx-pass.js";

const MAX_CAPSULES = 32768;

export class WorldRenderer {
  constructor(canvas, { trial = false } = {}) {
    this.canvas = canvas;
    this.trial = trial;
    const gl = canvas.getContext("webgl2", { antialias: false, alpha: false, depth: false, preserveDrawingBuffer: true, powerPreference: "high-performance" });
    if (!gl) throw new Error("WebGL2 is not available in this browser.");
    this.gl = gl; this.dpr = 1; this.width = 1; this.height = 1;

    this.p1 = createProgram(gl, VS_BODY_PASS, FS_BODY_PASS);
    this.p2 = createProgram(gl, VS_LIGHT_PASS, FS_LIGHT_PASS);
    this.pFx = createProgram(gl, VS_FX_PASS, FS_FX_PASS);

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

    this.geometry = new BodyGeometryBuilder(MAX_CAPSULES);
    this.effects = new WaterEffects();

    const bodyGeo = createInstancedVao(gl, this.geometry.buf.byteLength, 3);
    this.vb = bodyGeo.vb;
    this.vao = bodyGeo.vao;

    const fxGeo = createInstancedVao(gl, this.effects.buf.byteLength, 2);
    this.fxVb = fxGeo.vb;
    this.fxVao = fxGeo.vao;

    this.textures = [];
    this.fbo = null;
    this.depthRb = null;

    this.fieldTex = gl.createTexture();
    this.fieldW = 0;
    this.fieldH = 0;
    this.fieldBytes = null;
    this.fieldTick = 0;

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
    return {
      renderer: String(ext ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER)),
      vendor: String(ext ? gl.getParameter(ext.UNMASKED_VENDOR_WEBGL) : gl.getParameter(gl.VENDOR)),
    };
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

  addEffect(type, wx, wy, nowMs) {
    this.effects.add(type, wx, wy, nowMs);
  }

  resize(cssW, cssH) {
    const gl = this.gl;
    if (!gl) return;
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
    this.textures.forEach((t, i) => gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0 + i, gl.TEXTURE_2D, t, 0));
    this.depthRb = gl.createRenderbuffer();
    gl.bindRenderbuffer(gl.RENDERBUFFER, this.depthRb);
    gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, pw, ph);
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, this.depthRb);
    gl.drawBuffers([gl.COLOR_ATTACHMENT0, gl.COLOR_ATTACHMENT1, gl.COLOR_ATTACHMENT2]);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  _uploadFields(world) {
    const light = world.field("light");
    const nutrient = world.field("nutrient");
    const waste = world.field("waste");
    if (!light || !nutrient || !waste) return;

    const w = light.width, h = light.height, len = w * h;
    const resized = !this.fieldBytes || this.fieldW !== w || this.fieldH !== h;
    if (resized) {
      this.fieldW = w;
      this.fieldH = h;
      this.fieldBytes = new Uint8Array(len * 4);
    }

    const out = this.fieldBytes, ld = light.data, nd = nutrient.data, wd = waste.data;
    for (let i = 0; i < len; i++) {
      const o = i * 4;
      out[o] = Math.min(255, Math.max(0, (ld[i] * 170) | 0));
      out[o + 1] = Math.min(255, Math.max(0, (nd[i] * 210) | 0));
      out[o + 2] = Math.min(255, Math.max(0, (wd[i] * 220) | 0));
      out[o + 3] = 255;
    }

    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, this.fieldTex);
    if (!resized) {
      gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, w, h, gl.RGBA, gl.UNSIGNED_BYTE, out);
      return;
    }
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, out);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  }

  // Captures a crisp, unstretched 240x240 square centre crop of the live microscope view.
  capturePortraitBlob() {
    return new Promise((resolve) => {
      const cw = this.canvas.width, ch = this.canvas.height;
      if (!cw || !ch) { resolve(null); return; }
      const side = Math.max(120, Math.round(Math.min(cw, ch) * 0.64));
      const out = document.createElement("canvas");
      out.width = 240; out.height = 240;
      const ctx = out.getContext("2d");
      if (!ctx) { resolve(null); return; }
      ctx.drawImage(this.canvas, Math.floor((cw - side) * 0.5), Math.floor((ch - side) * 0.5), side, side, 0, 0, 240, 240);
      out.toBlob((blob) => (blob ? resolve(blob) : out.toBlob((png) => resolve(png || null), "image/png")), "image/webp", 0.84);
    });
  }

  render(world, camera, state) {
    const gl = this.gl;
    if (!gl) return;
    const nowMs = state.nowMs;
    const timeSec = nowMs * 0.001;
    const reducedMotion = Boolean(state.reducedMotion);

    this.fieldTick++;
    // A paused view can jump to another moment and then stop drawing.
    if (state.refreshFields || !this.fieldBytes || this.fieldTick % 4 === 0) {
      this._uploadFields(world);
    }

    const capsuleCount = this.geometry.build(world, camera, {
      width: this.width,
      height: this.height,
      dpr: this.dpr,
      timeSec,
      reducedMotion,
    });

    // Pass 1: Geometry G-buffer
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.fbo);
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LESS);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

    if (capsuleCount > 0) {
      gl.useProgram(this.p1);
      gl.uniform2f(this.u1Res, this.canvas.width, this.canvas.height);
      gl.bindVertexArray(this.vao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.vb);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, this.geometry.buf, 0, capsuleCount * FLOATS_PER_CAPSULE);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, capsuleCount);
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
    gl.uniform1i(u.u_A, 0); gl.uniform1i(u.u_B, 1); gl.uniform1i(u.u_G, 2); gl.uniform1i(u.u_field, 3);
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
    } else gl.uniform4f(u.u_lamp, 0, 0, 1, 0);

    const follow = state.followMarker;
    if (follow && follow.active) {
      const fp = camera.worldToScreen(follow.x, follow.y);
      gl.uniform4f(u.u_follow, fp.x * this.dpr, fp.y * this.dpr, follow.radiusPx * this.dpr, 1.0);
    } else gl.uniform4f(u.u_follow, 0, 0, 1, 0);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);

    // Pass 3: Subtle water event effects
    const fxCount = this.effects.packInstances(camera, {
      dpr: this.dpr,
      nowMs,
      lightVal: state.light,
      reducedMotion,
      specimenRgb: this.palette.specimen,
    });
    if (fxCount > 0) {
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
      gl.useProgram(this.pFx);
      gl.uniform2f(this.uFxRes, this.canvas.width, this.canvas.height);
      gl.bindVertexArray(this.fxVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.fxVb);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, this.effects.buf, 0, fxCount * 8);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, fxCount);
      gl.disable(gl.BLEND);
    }
  }

  destroy() {
    const gl = this.gl;
    if (!gl) return;
    try {
      gl.getExtension("WEBGL_lose_context")?.loseContext();
    } catch {}
    this.gl = null;
  }
}
