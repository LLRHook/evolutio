// Water and creature touch/pointer/wheel/keyboard interactions.
// Tap water to feed, drag slowly to pan, drag quickly to stir, press and hold for light,
// tap a creature to follow and meet it, wheel or pinch to zoom.
// Safe to change: drag thresholds, feeding amounts, or stir strength.

export function bindWorldInput(canvas, { camera, onFirstTouch, onFeed, onStir, onLamp, onPick, onClearFollow, onGesture }) {
  const pointers = new Map();
  let primaryId = null;
  let downX = 0;
  let downY = 0;
  let lastX = 0;
  let lastY = 0;
  let lastTime = 0;
  let movedDist = 0;
  let mode = "idle"; // idle | pan | stir | lamp | pinch
  let holdTimer = null;
  let pinchDist = 0;

  function cancelHold() {
    if (holdTimer) {
      clearTimeout(holdTimer);
      holdTimer = null;
    }
  }

  function pointerDistance() {
    const pts = Array.from(pointers.values());
    if (pts.length < 2) return 0;
    return Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y);
  }

  function pointerMidpoint() {
    const pts = Array.from(pointers.values());
    if (pts.length < 2) return { x: 0, y: 0 };
    return { x: (pts[0].x + pts[1].x) * 0.5, y: (pts[0].y + pts[1].y) * 0.5 };
  }

  canvas.addEventListener("pointerdown", (ev) => {
    if (ev.button !== 0 && ev.pointerType === "mouse") return;
    if (onGesture) onGesture();
    canvas.setPointerCapture(ev.pointerId);
    const rect = canvas.getBoundingClientRect();
    const sx = ev.clientX - rect.left;
    const sy = ev.clientY - rect.top;
    pointers.set(ev.pointerId, { x: sx, y: sy });

    if (pointers.size === 2) {
      cancelHold();
      mode = "pinch";
      pinchDist = pointerDistance();
      onLamp(null);
      return;
    }

    primaryId = ev.pointerId;
    downX = lastX = sx;
    downY = lastY = sy;
    lastTime = performance.now();
    movedDist = 0;
    mode = "idle";

    cancelHold();
    holdTimer = setTimeout(() => {
      if (mode === "idle" && movedDist < 10) {
        mode = "lamp";
        const w = camera.screenToWorld(lastX, lastY);
        onLamp({ x: w.x, y: w.y, active: true });
      }
    }, 300);
  });

  canvas.addEventListener("pointermove", (ev) => {
    if (!pointers.has(ev.pointerId)) return;
    const rect = canvas.getBoundingClientRect();
    const sx = ev.clientX - rect.left;
    const sy = ev.clientY - rect.top;
    pointers.set(ev.pointerId, { x: sx, y: sy });

    if (mode === "pinch" && pointers.size >= 2) {
      const nextDist = pointerDistance();
      if (pinchDist > 8 && nextDist > 8) {
        const mid = pointerMidpoint();
        camera.zoomAtScreen(nextDist / pinchDist, mid.x, mid.y);
      }
      pinchDist = nextDist;
      return;
    }

    if (ev.pointerId !== primaryId) return;

    const now = performance.now();
    const dx = sx - lastX;
    const dy = sy - lastY;
    const stepDist = Math.hypot(dx, dy);
    const dt = Math.max(8, now - lastTime);
    const speedPxPerMs = stepDist / dt;
    movedDist += stepDist;

    if (mode === "lamp") {
      const w = camera.screenToWorld(sx, sy);
      onLamp({ x: w.x, y: w.y, active: true });
    } else {
      if (movedDist > 8) {
        cancelHold();
        if (mode === "idle") {
          mode = ev.shiftKey || speedPxPerMs > 0.72 ? "stir" : "pan";
        }
      }
      if (mode === "pan") {
        camera.panByScreen(dx, dy);
      } else if (mode === "stir") {
        const w = camera.screenToWorld(sx, sy);
        onStir(w.x, w.y, dx / camera.zoom, dy / camera.zoom);
      }
    }

    lastX = sx;
    lastY = sy;
    lastTime = now;
  });

  function finishPointer(ev) {
    if (!pointers.has(ev.pointerId)) return;
    const rect = canvas.getBoundingClientRect();
    const sx = ev.clientX - rect.left;
    const sy = ev.clientY - rect.top;
    pointers.delete(ev.pointerId);

    if (ev.pointerId === primaryId) {
      cancelHold();
      if (mode === "lamp") {
        onLamp(null);
      } else if (mode === "idle" && movedDist < 10) {
        const w = camera.screenToWorld(sx, sy);
        if (onFirstTouch && onFirstTouch(w.x, w.y)) {
          // Handled as first light touch.
        } else if (!onPick(w.x, w.y, sx, sy)) {
          onFeed(w.x, w.y);
        }
      }
      primaryId = null;
      mode = "idle";
    }
    if (pointers.size < 2 && mode === "pinch") {
      mode = "idle";
    }
  }

  canvas.addEventListener("pointerup", finishPointer);
  canvas.addEventListener("pointercancel", finishPointer);

  canvas.addEventListener(
    "wheel",
    (ev) => {
      ev.preventDefault();
      if (onGesture) onGesture();
      const rect = canvas.getBoundingClientRect();
      const sx = ev.clientX - rect.left;
      const sy = ev.clientY - rect.top;
      const delta = Math.max(-140, Math.min(140, ev.deltaY));
      const factor = Math.exp(-delta * 0.0015);
      camera.zoomAtScreen(factor, sx, sy);
    },
    { passive: false },
  );

  window.addEventListener("keydown", (ev) => {
    if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === "e") {
      ev.preventDefault();
      if (window.parent && window.parent !== window) {
        window.parent.postMessage({ type: "evo:toggle-coil" }, location.origin);
      }
      return;
    }
    if (ev.metaKey || ev.ctrlKey || ev.altKey) return;
    const step = 46;
    if (ev.key === "ArrowLeft") {
      camera.panByScreen(step, 0);
    } else if (ev.key === "ArrowRight") {
      camera.panByScreen(-step, 0);
    } else if (ev.key === "ArrowUp") {
      camera.panByScreen(0, step);
    } else if (ev.key === "ArrowDown") {
      camera.panByScreen(0, -step);
    } else if (ev.key === "+" || ev.key === "=") {
      camera.zoomAtScreen(1.18, camera.viewportWidth * 0.5, camera.viewportHeight * 0.5);
    } else if (ev.key === "-") {
      camera.zoomAtScreen(0.85, camera.viewportWidth * 0.5, camera.viewportHeight * 0.5);
    } else if (ev.key === "0") {
      camera.frameWorld(false);
    } else if (ev.key === "Escape") {
      onClearFollow();
    }
  });
}
