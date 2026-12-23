// World save and restore envelope.
// Packs a small JSON metadata block ahead of Vita's binary snapshot so the world, camera,
// first-light state, and turning-point history survive wishes and reloads.
// Safe to change: add new fields inside `meta`; always keep backward-compatible defaults.

const MAGIC = [0x45, 0x56, 0x4f, 0x31]; // "EVO1"
const VITA_MAGIC = [0x56, 0x49, 0x54, 0x41]; // "VITA"

const encoder = new TextEncoder();
const decoder = new TextDecoder();

function hasMagic(bytes, magic) {
  if (!bytes || bytes.byteLength < magic.length) return false;
  for (let i = 0; i < magic.length; i++) {
    if (bytes[i] !== magic[i]) return false;
  }
  return true;
}

export function encodeWorldSave(snapshotBytes, meta) {
  const snap = snapshotBytes instanceof Uint8Array ? snapshotBytes : new Uint8Array(snapshotBytes || 0);
  const metaBytes = encoder.encode(JSON.stringify(meta || {}));
  const out = new Uint8Array(8 + metaBytes.byteLength + snap.byteLength);
  out.set(MAGIC, 0);
  const view = new DataView(out.buffer);
  view.setUint32(4, metaBytes.byteLength, true);
  out.set(metaBytes, 8);
  out.set(snap, 8 + metaBytes.byteLength);
  return out;
}

export function decodeWorldSave(rawBytes) {
  if (!rawBytes || rawBytes.byteLength < 8) return null;
  const bytes = rawBytes instanceof Uint8Array ? rawBytes : new Uint8Array(rawBytes);

  if (hasMagic(bytes, MAGIC)) {
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const metaLen = view.getUint32(4, true);
    if (8 + metaLen > bytes.byteLength) return null;
    let meta = {};
    try {
      meta = JSON.parse(decoder.decode(bytes.subarray(8, 8 + metaLen))) || {};
    } catch {
      meta = {};
    }
    const snapshot = bytes.subarray(8 + metaLen);
    return {
      meta,
      snapshot: snapshot.byteLength > 0 ? snapshot : null,
    };
  }

  if (hasMagic(bytes, VITA_MAGIC)) {
    return {
      meta: { firstLightDone: true },
      snapshot: bytes,
    };
  }

  return null;
}

export async function loadLaws() {
  try {
    const res = await fetch("./laws.json", { cache: "no-store" });
    if (res.ok) return await res.json();
  } catch {}
  return {};
}

export async function createOrRestoreWorld(Vita, evo, laws, params) {
  let world = null;
  let savedMeta = null;
  try {
    const savedBytes = await evo.load();
    if (savedBytes && savedBytes.byteLength > 0) {
      const decoded = decodeWorldSave(savedBytes);
      if (decoded && decoded.snapshot) {
        world = await Vita.restore(decoded.snapshot, laws);
        savedMeta = decoded.meta || {};
      }
    }
  } catch {
    world = null;
  }

  const seedParam = Number(params.get("seed"));
  const seed = Number.isFinite(seedParam) && seedParam > 0 ? seedParam : 1;
  if (!world) world = await Vita.create({ seed, laws });

  const ffSteps = Math.max(0, Math.min(250_000, Math.trunc(Number(params.get("fastForward")) || 0)));
  if (ffSteps > 0) {
    world.step(ffSteps);
    world.events();
  }
  return { world, savedMeta, ffSteps };
}
