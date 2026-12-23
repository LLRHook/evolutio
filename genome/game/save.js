// World save and restore envelope.
// Packs a small JSON metadata block ahead of Vita's binary snapshot, refuses to overwrite
// a world whose save cannot be opened (falling back to the previous save first), fails loudly
// on broken laws.json or unreadable saves in trials, and picks a random seed for brand-new worlds.
// Safe to change: add new fields inside `meta` or use `evo.keep(name, value)` for extra state.

const MAGIC = [0x45, 0x56, 0x4f, 0x31]; // "EVO1"
const VITA_MAGIC = [0x56, 0x49, 0x54, 0x41]; // "VITA"

const encoder = new TextEncoder();
const decoder = new TextDecoder();

function hasMagic(bytes, magic) {
  if (!bytes || bytes.byteLength < magic.length) return false;
  for (let i = 0; i < magic.length; i++) if (bytes[i] !== magic[i]) return false;
  return true;
}

function randomFirstSeed() {
  try {
    const arr = new Uint32Array(1);
    crypto.getRandomValues(arr);
    return (arr[0] & 0x7fff_ffff) || 1;
  } catch {
    return (Math.floor(Math.random() * 0x7fff_fffe) + 1) >>> 0;
  }
}

export function encodeWorldSave(snapshotBytes, meta) {
  const snap = snapshotBytes instanceof Uint8Array ? snapshotBytes : new Uint8Array(snapshotBytes || 0);
  const metaBytes = encoder.encode(JSON.stringify(meta || {}));
  const out = new Uint8Array(8 + metaBytes.byteLength + snap.byteLength);
  out.set(MAGIC, 0);
  new DataView(out.buffer).setUint32(4, metaBytes.byteLength, true);
  out.set(metaBytes, 8);
  out.set(snap, 8 + metaBytes.byteLength);
  return out;
}

export function decodeWorldSave(rawBytes) {
  if (!rawBytes || rawBytes.byteLength < 8) return null;
  const bytes = rawBytes instanceof Uint8Array ? rawBytes : new Uint8Array(rawBytes);

  if (hasMagic(bytes, MAGIC)) {
    const metaLen = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(4, true);
    if (8 + metaLen > bytes.byteLength) return null;
    let meta = {};
    try { meta = JSON.parse(decoder.decode(bytes.subarray(8, 8 + metaLen))) || {}; } catch { return null; }
    const snapshot = bytes.subarray(8 + metaLen);
    return snapshot.byteLength > 0 ? { meta, snapshot } : null;
  }

  if (hasMagic(bytes, VITA_MAGIC)) {
    return { meta: { firstLightDone: true }, snapshot: bytes };
  }

  return null;
}

export async function loadLaws() {
  const res = await fetch("./laws.json", { cache: "no-store" });
  if (!res.ok) throw new Error(`Could not load laws.json (HTTP ${res.status}).`);
  const parsed = await res.json();
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("laws.json must contain a JSON object.");
  }
  return parsed;
}

async function tryDecodeAndRestore(Vita, rawBytes, laws) {
  const decoded = decodeWorldSave(rawBytes);
  if (!decoded || !decoded.snapshot) throw new Error("Save file is damaged or not a Vita world.");
  const world = await Vita.restore(decoded.snapshot, laws);
  return { world, savedMeta: decoded.meta || {} };
}

export async function createOrRestoreWorld(Vita, evo, laws, params) {
  let latestBytes = null;
  try {
    latestBytes = await evo.load();
  } catch (err) {
    if (evo.trial) throw err;
    return { failed: true, reason: "Your saved world could not be reached. Nothing has been overwritten." };
  }

  let world = null;
  let savedMeta = null;
  let recoveredFromPrevious = false;

  if (latestBytes && latestBytes.byteLength > 0) {
    try {
      const r = await tryDecodeAndRestore(Vita, latestBytes, laws);
      world = r.world;
      savedMeta = r.savedMeta;
    } catch (latestErr) {
      if (evo.trial) {
        evo.cannotOpen(`Saved world could not be opened: ${latestErr.message}`);
        throw latestErr;
      }
      // Try the previous save before stopping.
      try {
        const prevBytes = await evo.load({ which: "previous" });
        if (prevBytes && prevBytes.byteLength > 0) {
          const r = await tryDecodeAndRestore(Vita, prevBytes, laws);
          world = r.world;
          savedMeta = r.savedMeta;
          recoveredFromPrevious = true;
        }
      } catch {}

      if (!world) {
        return {
          failed: true,
          reason: "Your saved world could not be opened. Nothing was overwritten, and earlier moments are kept in Recovery.",
        };
      }
    }
  } else {
    const seedParam = Number(params.get("seed"));
    const seed = Number.isFinite(seedParam) && seedParam > 0 ? Math.trunc(seedParam) : randomFirstSeed();
    world = await Vita.create({ seed, laws });
    savedMeta = { seed };
  }

  const ffSteps = Math.max(0, Math.min(250_000, Math.trunc(Number(params.get("fastForward")) || 0)));
  if (ffSteps > 0) {
    world.step(ffSteps);
    world.events();
  }
  return { failed: false, world, savedMeta, ffSteps, recoveredFromPrevious };
}
