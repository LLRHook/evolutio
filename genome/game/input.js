// Water and creature touch/pointer/wheel/keyboard interactions.
// Tap water to feed, drag slowly to pan, drag quickly to stir, press and hold for light,
// tap a creature to follow and meet it, wheel or pinch to zoom.
// Keyboard: Enter/Space begins first light; F/Space feeds; M meets nearest creature;
// L gathers light; arrows pan; +/-/0 zoom; Escape unfollows.
// Safe to change: drag thresholds, feeding amounts, or stir strength.

export function bindWorldInput(
  canvas,
  { camera, onFirstTouch, onFeed, onStir, onLamp, onPick, onPickNearest, onClearFollow, isFollowing, onGesture, onActivity },
) {
  const pointers = new Map();
  let primaryId = null;
  let lastX = 0, lastY = 0, lastTime = 0, movedDist = 0;
  let mode = "idle"; // idle | pan | stir | lamp | pinch
  let holdTimer = null;
  let keyLampTimer = null;
  let pinchDist = 0;

  const cancelHold = () => { if (holdTimer) { clearTimeout(holdTimer); holdTimer = null; } };
  const noteAct = () => { if (onActivity) onActivity(); };

  function pointerDistance() {
    const pts = Array.from(pointers.values());
    return pts.length < 2 ? 0 : Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y);
  }

  function pointerMidpoint() {
    const pts = Array.from(pointers.values());
    return pts.length < 2 ? { x: 0, y: 0 } : { x: (pts[0].x + pts[1].x) * 0.5, y: (pts[0].y + pts[1].y) * 0.5 };
  }

  function clearActiveInteractions() {
    cancelHold();
    if (keyLampTimer) { clearTimeout(keyLampTimer); keyLampTimer = null; }
    pointers.clear();
    primaryId = null;
    if (mode === "lamp") onLamp(null);
    mode = "idle";
  }

  window.addEventListener("blur", clearActiveInteractions);

  canvas.addEventListener("pointerdown", (ev) => {
    if (ev.button !== 0 && ev.pointerType === "mouse") return;
    if (onGesture) onGesture();
    noteAct();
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
    lastX = sx; lastY = sy;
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
    const dx = sx - lastX, dy = sy - lastY;
    const stepDist = Math.hypot(dx, dy);
    const speedPxPerMs = stepDist / Math.max(8, now - lastTime);
    movedDist += stepDist;

    if (mode === "lamp") {
      const w = camera.screenToWorld(sx, sy);
      onLamp({ x: w.x, y: w.y, active: true });
    } else {
      if (movedDist > 8) {
        cancelHold();
        if (mode === "idle") mode = ev.shiftKey || speedPxPerMs > 0.72 ? "stir" : "pan";
      }
      if (mode === "pan") {
        camera.panByScreen(dx, dy);
      } else if (mode === "stir") {
        const w = camera.screenToWorld(sx, sy);
        onStir(w.x, w.y, dx / camera.zoom, dy / camera.zoom);
      }
    }
    lastX = sx; lastY = sy; lastTime = now;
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
    if (pointers.size < 2 && mode === "pinch") mode = "idle";
  }

  canvas.addEventListener("pointerup", finishPointer);
  canvas.addEventListener("pointercancel", finishPointer);

  canvas.addEventListener(
    "wheel",
    (ev) => {
      ev.preventDefault();
      if (onGesture) onGesture();
      noteAct();
      const rect = canvas.getBoundingClientRect();
      const delta = Math.max(-140, Math.min(140, ev.deltaY));
      camera.zoomAtScreen(Math.exp(-delta * 0.0015), ev.clientX - rect.left, ev.clientY - rect.top);
    },
    { passive: false },
  );

  window.addEventListener("keydown", (ev) => {
    if (ev.metaKey || ev.ctrlKey || ev.altKey) return;
    const tag = ev.target && ev.target.tagName;
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "BUTTON") return;

    if (onGesture) onGesture();
    noteAct();
    const step = 46;
    const key = ev.key;

    if (key === "Enter" || key === " ") {
      if (onFirstTouch && onFirstTouch(camera.x, camera.y)) {
        ev.preventDefault();
        return;
      }
      if (key === " ") {
        ev.preventDefault();
        onFeed(camera.x, camera.y);
        return;
      }
    }

    if (key === "f" || key === "F") {
      onFeed(camera.x, camera.y);
    } else if (key === "m" || key === "M") {
      if (onPickNearest) onPickNearest();
    } else if (key === "l" || key === "L") {
      if (keyLampTimer) clearTimeout(keyLampTimer);
      onLamp({ x: camera.x, y: camera.y, active: true });
      keyLampTimer = setTimeout(() => { onLamp(null); keyLampTimer = null; }, 1200);
    } else if (key === "ArrowLeft") {
      camera.panByScreen(step, 0);
    } else if (key === "ArrowRight") {
      camera.panByScreen(-step, 0);
    } else if (key === "ArrowUp") {
      camera.panByScreen(0, step);
    } else if (key === "ArrowDown") {
      camera.panByScreen(0, -step);
    } else if (key === "+" || key === "=") {
      camera.zoomAtScreen(1.18, camera.viewportWidth * 0.5, camera.viewportHeight * 0.5);
    } else if (key === "-") {
      camera.zoomAtScreen(0.85, camera.viewportWidth * 0.5, camera.viewportHeight * 0.5);
    } else if (key === "0") {
      camera.frameWorld(false);
    } else if (key === "Escape") {
      if (isFollowing && isFollowing()) {
        ev.preventDefault();
        onClearFollow();
      }
    }
  });
}
