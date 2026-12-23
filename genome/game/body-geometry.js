// Builds smooth, curved, organic creature capsules from Vita's 10-float `world.segments` view.
// Joins segments with Hermite-curved sub-capsules and gentle organic swellings at each segment
// so worms and limbs curve continuously instead of bending like drainpipes.
// Safe to change: eye tucking, tail curves, spike length, or segment swelling proportions.

export const FLOATS_PER_CAPSULE = 12;

export class BodyGeometryBuilder {
  constructor(maxCapsules = 32768) {
    this.maxCapsules = maxCapsules;
    this.buf = new Float32Array(maxCapsules * FLOATS_PER_CAPSULE);
    this.count = 0;
    this._hasChild = new Uint8Array(maxCapsules);
    this._firstChild = new Int32Array(maxCapsules);
  }

  _push(ax, ay, bx, by, ra, rb, hue, cid, kindA, kindB, flexOrAngle, energy) {
    if (this.count >= this.maxCapsules) return;
    const o = this.count * FLOATS_PER_CAPSULE;
    const b = this.buf;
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
    this.count++;
  }

  // Emits a smooth 2-part curved link with soft swelling at endpoints and gentle anatomical waist.
  _pushCurvedLink(ax, ay, bx, by, tpx, tpy, tsx, tsy, ra, rb, hue, cid, kindA, kindB, flex, energy, highDetail) {
    if (!highDetail) {
      this._push(ax, ay, bx, by, ra, rb, hue, cid, kindA, kindB, flex, energy);
      return;
    }
    const dist = Math.hypot(bx - ax, by - ay);
    // Cubic Hermite midpoint creates C1-continuous curves across multi-segment chains.
    const curveAmp = Math.min(dist * 0.16, Math.max(ra, rb) * 0.65);
    const mx = (ax + bx) * 0.5 + (tpx - tsx) * curveAmp;
    const my = (ay + by) * 0.5 + (tpy - tsy) * curveAmp;
    const midR = (ra + rb) * 0.43; // gentle waist between swollen segments
    this._push(ax, ay, mx, my, ra, midR, hue, cid, kindA, kindA, flex, energy);
    this._push(mx, my, bx, by, midR, rb, hue, cid, kindA, kindB, flex, energy);
  }

  build(world, camera, { width, height, dpr, timeSec, reducedMotion }) {
    this.count = 0;
    const segs = world.segments;
    const creatures = world.creatures;
    const count = creatures.count;
    if (!count || !segs || segs.length < 10) return 0;

    const totalSegs = (segs.length / 10) | 0;
    if (totalSegs > this._hasChild.length) {
      this._hasChild = new Uint8Array(totalSegs + 1024);
      this._firstChild = new Int32Array(totalSegs + 1024);
    }
    this._hasChild.fill(0, 0, totalSegs);
    this._firstChild.fill(-1, 0, totalSegs);
    for (let s = 0; s < totalSegs; s++) {
      const p = segs[s * 10 + 8] | 0;
      const kd = Math.round(segs[s * 10 + 4]);
      if (p >= 0 && p < totalSegs) {
        this._hasChild[p] = 1;
        // Prefer structural body/leaf/tail/shell/store child for smooth spline tangent.
        if (this._firstChild[p] < 0 && kd !== 5 && kd !== 3) {
          this._firstChild[p] = s;
        }
      }
    }

    const bounds = camera.visibleBounds(95);
    const ids = creatures.id;
    const cxs = creatures.x;
    const cys = creatures.y;
    const vxs = creatures.vx;
    const vys = creatures.vy;
    const firsts = creatures.firstSegment;
    const counts = creatures.segmentCount;

    const scale = camera.zoom * dpr;
    const halfW = width * 0.5 * dpr;
    const halfH = height * 0.5 * dpr;
    const camX = camera.x;
    const camY = camera.y;
    const toSx = (wx) => (wx - camX) * scale + halfW;
    const toSy = (wy) => (wy - camY) * scale + halfH;

    for (let ci = 0; ci < count; ci++) {
      const cx = cxs[ci];
      const cy = cys[ci];
      if (cx < bounds.minX || cx > bounds.maxX || cy < bounds.minY || cy > bounds.maxY) continue;

      const first = firsts[ci];
      const segCount = counts[ci];
      if (segCount === 0 || first + segCount > totalSegs) continue;

      const cidHash = ((ids[ci] * 2654435761) >>> 0) / 4294967296;
      const vx = vxs[ci];
      const vy = vys[ci];
      const speed = Math.hypot(vx, vy);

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
      if (segCount > 1 && speed < 0.25) {
        let fx = 0, fy = 0;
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
        const jx = reducedMotion ? 0 : Math.cos(timeSec * 1.9 + cidHash * 18) * 0.14;
        const jy = reducedMotion ? 0 : Math.sin(timeSec * 2.3 + cidHash * 27) * 0.14;
        const sr = rootR * pulse * scale;
        const sx = toSx(rootX + jx);
        const sy = toSy(rootY + jy);
        const stretch = Math.min(0.22, speed * 0.35);
        this._push(
          sx - hx * sr * (0.04 + stretch), sy - hy * sr * (0.04 + stretch),
          sx + hx * sr * (0.04 + stretch), sy + hy * sr * (0.04 + stretch),
          sr * (0.98 - stretch * 0.12), sr,
          rootHue, cidHash, 0, 0, 0, rootEnergy,
        );
        if (sr > 16 * dpr) {
          const nx = sx + sr * 0.21;
          const ny = sy - sr * 0.13;
          this._push(
            nx - sr * 0.02, ny, nx + sr * 0.02, ny + sr * 0.01,
            sr * 0.31, sr * 0.30, rootHue, (cidHash + 0.02) % 1, 1, 1, 0, rootEnergy,
          );
        }
        continue;
      }

      // Multi-segment organism: organic root torso, then curved continuous limbs.
      const rsx = toSx(rootX);
      const rsy = toSy(rootY);
      const rsr = rootR * scale;
      const highDetail = rsr > 3.2 * dpr;

      this._push(
        rsx - hx * rsr * 0.20, rsy - hy * rsr * 0.20,
        rsx + hx * rsr * 0.24, rsy + hy * rsr * 0.24,
        rsr * 0.90, rsr * 1.0,
        rootHue, cidHash, 0, 0, 0, rootEnergy,
      );

      for (let k = 1; k < segCount; k++) {
        const sIdx = first + k;
        const o = sIdx * 10;
        const wx = segs[o], wy = segs[o + 1], wr = segs[o + 2];
        const kind = Math.round(segs[o + 4]);
        const hue = segs[o + 5], energy = segs[o + 6];
        const parentIdx = segs[o + 8] | 0;
        const flex = segs[o + 9];

        const pIdx = parentIdx >= first && parentIdx < first + segCount ? parentIdx : first;
        const po = pIdx * 10;
        const ax = toSx(segs[po]), ay = toSy(segs[po + 1]);
        const ar = segs[po + 2] * scale;
        const pKind = Math.round(segs[po + 4]);

        const bx = toSx(wx), by = toSy(wy);
        const br = wr * scale;
        const dx = bx - ax, dy = by - ay;
        const dist = Math.hypot(dx, dy);
        const ux = dist > 0.01 ? dx / dist : hx;
        const uy = dist > 0.01 ? dy / dist : hy;
        const pxn = -uy, pyn = ux;
        const isTip = this._hasChild[sIdx] === 0;

        if (kind === 5) {
          // Eye: tucked tightly onto parent rim so it reads cleanly up close and never floats.
          const maxEyeDist = Math.min(dist * 0.54, ar * 0.62);
          const ex = ax + ux * maxEyeDist;
          const ey = ay + uy * maxEyeDist;
          const er = Math.max(1.8 * dpr, Math.min(br * 0.60, ar * 0.40));
          this._push(ex, ey, ex + 0.1, ey, er, er, hue, cidHash, 5, 5, headAngle, energy);
          continue;
        }

        if (kind === 2) {
          const snoutX = ax + dx * 0.90, snoutY = ay + dy * 0.90;
          this._push(ax, ay, snoutX, snoutY, ar * 0.90, br * 0.78, hue, cidHash, pKind === 5 ? 0 : pKind, 0, flex, energy);
          this._push(
            snoutX + ux * br * 0.10, snoutY + uy * br * 0.10,
            snoutX + ux * br * 0.34, snoutY + uy * br * 0.34,
            br * 0.34, br * 0.25, hue, cidHash, 2, 2, flex, energy,
          );
          continue;
        }

        if (kind === 3) {
          const baseX = ax + ux * ar * 0.45, baseY = ay + uy * ar * 0.45;
          const tipX = bx + ux * br * 1.15, tipY = by + uy * br * 1.15;
          this._push(baseX, baseY, tipX, tipY, br * 0.44, Math.max(0.75 * dpr, br * 0.07), hue + 0.05, cidHash, pKind === 5 ? 0 : pKind, 3, flex, energy);
          continue;
        }

        if (kind === 4) {
          // Tail: 3-part smooth flex-curved swimming fin tapering to a delicate whip.
          const bend = Math.max(-0.7, Math.min(0.7, flex)) * (reducedMotion ? 0.12 : 0.28);
          const midX = (ax + bx) * 0.5 + pxn * br * bend * 0.35;
          const midY = (ay + by) * 0.5 + pyn * br * bend * 0.35;
          const bCurvedX = bx + pxn * br * bend * 0.62;
          const bCurvedY = by + pyn * br * bend * 0.62;
          const finLen = br * (isTip ? 1.50 : 0.80);
          const tipX = bCurvedX + ux * finLen + pxn * br * bend * 1.15;
          const tipY = bCurvedY + uy * finLen + pyn * br * bend * 1.15;
          this._push(ax, ay, midX, midY, ar * 0.74, br * 0.54, hue, cidHash, pKind === 5 ? 0 : pKind, 4, flex, energy);
          this._push(midX, midY, bCurvedX, bCurvedY, br * 0.54, br * 0.40, hue, cidHash, 4, 4, flex, energy);
          this._push(bCurvedX, bCurvedY, tipX, tipY, br * 0.40, Math.max(0.75 * dpr, br * 0.07), hue + 0.03, cidHash, 4, 4, flex, energy);
          continue;
        }

        // Compute smooth Hermite endpoint tangents from grandparent and continuing child.
        let tpx = ux, tpy = uy;
        const gpIdx = segs[po + 8] | 0;
        if (gpIdx >= first && gpIdx < first + segCount) {
          const gpo = gpIdx * 10;
          const gdx = bx - toSx(segs[gpo]), gdy = by - toSy(segs[gpo + 1]);
          const gl = Math.hypot(gdx, gdy);
          if (gl > 0.5) { tpx = gdx / gl; tpy = gdy / gl; }
        }
        let tsx = ux, tsy = uy;
        const cIdx = this._firstChild[sIdx];
        if (cIdx >= first && cIdx < first + segCount) {
          const co = cIdx * 10;
          const cdx = toSx(segs[co]) - ax, cdy = toSy(segs[co + 1]) - ay;
          const cl = Math.hypot(cdx, cdy);
          if (cl > 0.5) { tsx = cdx / cl; tsy = cdy / cl; }
        }

        const safeParentKind = pKind === 5 || pKind === 2 ? 0 : pKind;
        if (kind === 1) {
          const sway = (reducedMotion ? 0 : Math.sin(timeSec * 2.2 + cidHash * 15 + k) * 0.10) + flex * 0.12;
          const endX = bx + ux * br * (isTip ? 0.34 : 0.10) + pxn * br * sway;
          const endY = by + uy * br * (isTip ? 0.34 : 0.10) + pyn * br * sway;
          this._pushCurvedLink(
            ax, ay, endX, endY, tpx, tpy, tsx, tsy,
            ar * 0.94, br * (isTip ? 0.92 : 0.98),
            hue, cidHash, safeParentKind, 1, flex, energy, highDetail,
          );
          continue;
        }

        // Body (0), Shell (6), Store (7): smooth curved links with gentle organic segment swellings.
        const endScale = kind === 6 ? 1.04 : kind === 7 ? 1.0 : isTip ? 0.86 : 0.98;
        const tipExtend = isTip && kind === 0 ? br * 0.22 : 0;
        this._pushCurvedLink(
          ax, ay, bx + ux * tipExtend, by + uy * tipExtend, tpx, tpy, tsx, tsy,
          ar * 0.94, br * endScale,
          hue, cidHash, safeParentKind, kind, flex, energy, highDetail,
        );
      }
    }
    return this.count;
  }
}
