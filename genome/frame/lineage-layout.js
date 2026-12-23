// Tidy upward tree-of-life layout and importance-based screen-space label placement.
// Safe to change: branch spacing (`LEVEL_GAP`, `SIBLING_GAP`) or label collision padding.

const LEVEL_GAP = 148;
const SIBLING_GAP = 220;

export function layoutLineageTree(lives, currentId) {
  const byId = new Map();
  const children = new Map();
  for (const life of lives) {
    byId.set(life.id, life);
    children.set(life.id, []);
  }
  const roots = [];
  for (const life of lives) {
    if (life.parent && children.has(life.parent)) children.get(life.parent).push(life);
    else roots.push(life);
  }
  if (roots.length === 0 && lives.length > 0) roots.push(lives[0]);

  const livingAncestors = new Set();
  let cur = currentId;
  let guard = 0;
  while (cur && byId.has(cur) && guard++ < 5000) {
    livingAncestors.add(cur);
    cur = byId.get(cur).parent;
  }

  for (const list of children.values()) {
    list.sort((a, b) => {
      const aSib = a.fate === "sibling" ? 1 : 0;
      const bSib = b.fate === "sibling" ? 1 : 0;
      if (aSib !== bSib) return aSib - bSib;
      return String(a.at || "").localeCompare(String(b.at || ""));
    });
  }

  const widths = new Map();
  const visitedMeasure = new Set();
  function measure(id) {
    if (visitedMeasure.has(id)) return 1;
    visitedMeasure.add(id);
    const kids = children.get(id) || [];
    if (kids.length === 0) {
      widths.set(id, 1);
      return 1;
    }
    let sum = 0;
    for (const k of kids) sum += measure(k.id);
    widths.set(id, Math.max(1, sum));
    return widths.get(id);
  }
  for (const r of roots) measure(r.id);

  const nodes = [];
  const edges = [];
  const nodeById = new Map();
  const visitedPlace = new Set();

  function place(life, depth, leftSlot) {
    if (visitedPlace.has(life.id)) return;
    visitedPlace.add(life.id);
    const w = widths.get(life.id) || 1;
    const cx = (leftSlot + w * 0.5) * SIBLING_GAP;
    const yOffset = life.fate === "sibling" ? LEVEL_GAP * 0.34 : 0;
    const cy = -depth * LEVEL_GAP + yOffset;
    const kids = children.get(life.id) || [];
    const isLiving = life.id === currentId;
    const isRoot = depth === 0;
    const onLivingPath = livingAncestors.has(life.id);
    const isSibling = life.fate === "sibling";

    // Priority determines which constant-size >=14px labels stay visible when crowded.
    const importance =
      (isLiving ? 1000 : 0) +
      (isRoot ? 700 : 0) +
      (kids.length > 1 ? 400 : 0) +
      (onLivingPath ? 220 : 0) +
      (isSibling ? 10 : 80) +
      depth * 0.1;

    const node = { life, x: cx, y: cy, depth, isLiving, isRoot, onLivingPath, isSibling, importance };
    nodes.push(node);
    nodeById.set(life.id, node);

    let cursor = leftSlot;
    for (const k of kids) {
      const kw = widths.get(k.id) || 1;
      place(k, depth + 1, cursor);
      const childNode = nodeById.get(k.id);
      if (childNode) {
        edges.push({
          from: node,
          to: childNode,
          isSibling: k.fate === "sibling",
          onLivingPath: livingAncestors.has(k.id),
        });
      }
      cursor += kw;
    }
  }

  let slotCursor = 0;
  for (const r of roots) {
    place(r, 0, slotCursor);
    slotCursor += widths.get(r.id) || 1;
  }

  let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
  for (const n of nodes) {
    minX = Math.min(minX, n.x - 60);
    maxX = Math.max(maxX, n.x + 60);
    minY = Math.min(minY, n.y - 60);
    maxY = Math.max(maxY, n.y + 60);
  }
  if (!Number.isFinite(minX)) { minX = -100; maxX = 100; minY = -100; maxY = 100; }

  return { nodes, edges, bounds: { minX, maxX, minY, maxY } };
}

// Resolves non-overlapping screen-space label boxes in descending order of importance.
export function resolveVisibleLabels(screenNodes, vw, vh) {
  const labelW = vw <= 680 ? 148 : 190;
  const labelH = 42;
  const sorted = [...screenNodes].sort((a, b) => b.node.importance - a.node.importance);
  const placed = [];
  const results = new Map();

  for (const item of sorted) {
    const { sx, sy, portraitSize, node } = item;
    if (sx < -40 || sx > vw + 40 || sy < -40 || sy > vh + 40) {
      results.set(node.life.id, { visible: false, side: "right" });
      continue;
    }
    const r = portraitSize * 0.5 + 10;
    const tryRight = { x0: sx + r, x1: sx + r + labelW, y0: sy - labelH * 0.5, y1: sy + labelH * 0.5, side: "right" };
    const tryLeft = { x0: sx - r - labelW, x1: sx - r, y0: sy - labelH * 0.5, y1: sy + labelH * 0.5, side: "left" };

    const fits = (box) => {
      if (box.x0 < 8 || box.x1 > vw - 8 || box.y0 < 6 || box.y1 > vh - 6) return false;
      for (const p of placed) {
        if (!(box.x1 + 8 < p.x0 || box.x0 - 8 > p.x1 || box.y1 + 6 < p.y0 || box.y0 - 6 > p.y1)) {
          return false;
        }
      }
      for (const other of screenNodes) {
        if (other.node.life.id === node.life.id) continue;
        const or = other.portraitSize * 0.5 + 8;
        const cx = Math.max(box.x0, Math.min(other.sx, box.x1));
        const cy = Math.max(box.y0, Math.min(other.sy, box.y1));
        if (Math.hypot(other.sx - cx, other.sy - cy) < or) return false;
      }
      return true;
    };

    if (fits(tryRight)) {
      placed.push(tryRight);
      results.set(node.life.id, { visible: true, side: "right" });
    } else if (fits(tryLeft)) {
      placed.push(tryLeft);
      results.set(node.life.id, { visible: true, side: "left" });
    } else {
      results.set(node.life.id, { visible: false, side: "right" });
    }
  }
  return results;
}
