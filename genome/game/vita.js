// Browser ES module wrapper for the raw Vita WebAssembly simulation.
// No wasm-bindgen, no bundler, no Node-only APIs.
// Typed-array views automatically refresh across WebAssembly memory growth.

const encoder = new TextEncoder();
const decoder = new TextDecoder();

const FIELD_IDS = {
  light: 0,
  nutrient: 1,
  waste: 2,
  flowX: 3,
  flowY: 4,
  flow_x: 3,
  flow_y: 4,
};

let defaultInstancePromise = null;

async function instantiateWasm(source) {
  if (source && typeof source === "object" && source.exports && source.exports.memory) {
    return source;
  }
  if (source instanceof WebAssembly.Module) {
    return WebAssembly.instantiate(source, {});
  }
  if (source instanceof ArrayBuffer || ArrayBuffer.isView(source)) {
    const bytes = source instanceof ArrayBuffer ? new Uint8Array(source) : source;
    const { instance } = await WebAssembly.instantiate(bytes, {});
    return instance;
  }

  const url =
    source instanceof URL
      ? source
      : typeof source === "string"
        ? new URL(source, import.meta.url)
        : new URL("../engine/vita.wasm", import.meta.url);

  if (typeof fetch !== "function") {
    throw new Error("Vita: pass wasm bytes or WebAssembly.Module when fetch is unavailable");
  }
  const resp = await fetch(url);
  if (!resp.ok) {
    throw new Error(`Vita: failed to load wasm (${resp.status})`);
  }
  if (typeof WebAssembly.instantiateStreaming === "function") {
    try {
      const { instance } = await WebAssembly.instantiateStreaming(resp.clone(), {});
      return instance;
    } catch {
      // Fallback when server sends non-wasm MIME type
    }
  }
  const buf = await resp.arrayBuffer();
  const { instance } = await WebAssembly.instantiate(buf, {});
  return instance;
}

async function getInstance(wasm) {
  if (wasm) {
    return instantiateWasm(wasm);
  }
  if (!defaultInstancePromise) {
    defaultInstancePromise = instantiateWasm(null).catch((err) => {
      defaultInstancePromise = null;
      throw err;
    });
  }
  return defaultInstancePromise;
}

function splitSeed(seed) {
  if (typeof seed === "bigint") {
    const lo = Number(seed & 0xffff_ffffn) >>> 0;
    const hi = Number((seed >> 32n) & 0xffff_ffffn) >>> 0;
    return [lo, hi];
  }
  const n = Number(seed);
  if (!Number.isFinite(n)) {
    return [1, 0];
  }
  const u = Math.trunc(Math.abs(n));
  const lo = u >>> 0;
  const hi = Math.floor(u / 0x1_0000_0000) >>> 0;
  return [lo, hi];
}

function toJsonString(value) {
  if (value == null) return "";
  if (typeof value === "string") return value;
  try {
    return JSON.stringify(value);
  } catch {
    return "";
  }
}

function withWasmBytes(exports, bytes, fn) {
  const len = bytes ? bytes.byteLength : 0;
  if (len === 0) {
    return fn(0, 0);
  }
  const ptr = exports.vita_alloc(len);
  if (!ptr) {
    throw new Error("Vita: wasm allocation failed");
  }
  try {
    new Uint8Array(exports.memory.buffer, ptr, len).set(bytes);
    return fn(ptr, len);
  } finally {
    exports.vita_dealloc(ptr, len);
  }
}

function withWasmString(exports, str, fn) {
  if (!str) {
    return fn(0, 0);
  }
  return withWasmBytes(exports, encoder.encode(str), fn);
}

function readOutBytes(exports, len) {
  if (!len) return new Uint8Array(0);
  const ptr = exports.vita_out_ptr();
  return new Uint8Array(exports.memory.buffer, ptr, len).slice();
}

function readOutString(exports, len) {
  if (!len) return "";
  const ptr = exports.vita_out_ptr();
  return decoder.decode(new Uint8Array(exports.memory.buffer, ptr, len));
}

function safeF32(v, fallback = 0) {
  const n = Number(v);
  return Number.isFinite(n) ? n : fallback;
}

function safeI32(v) {
  const n = Number(v);
  if (!Number.isFinite(n)) return -1;
  return Math.trunc(n);
}

class CachedView {
  constructor(Ctor) {
    this.Ctor = Ctor;
    this.buf = null;
    this.ptr = 0;
    this.len = 0;
    this.view = new Ctor(0);
  }

  get(memory, ptr, len) {
    const buffer = memory.buffer;
    if (!ptr || !len) {
      if (this.len !== 0) {
        this.buf = null;
        this.ptr = 0;
        this.len = 0;
        this.view = new this.Ctor(0);
      }
      return this.view;
    }
    if (this.buf !== buffer || this.ptr !== ptr || this.len !== len) {
      this.buf = buffer;
      this.ptr = ptr;
      this.len = len;
      this.view = new this.Ctor(buffer, ptr, len);
    }
    return this.view;
  }
}

export class VitaWorld {
  constructor(instance, handle) {
    this._instance = instance;
    this._ex = instance.exports;
    this._handle = handle;
    this._segCache = new CachedView(Float32Array);
    this._fieldCaches = new Map();
    this._colCaches = [
      new CachedView(Uint32Array), // 0 id
      new CachedView(Uint32Array), // 1 species
      new CachedView(Float32Array), // 2 x
      new CachedView(Float32Array), // 3 y
      new CachedView(Float32Array), // 4 vx
      new CachedView(Float32Array), // 5 vy
      new CachedView(Float32Array), // 6 energy
      new CachedView(Uint32Array), // 7 age
      new CachedView(Uint32Array), // 8 generation
      new CachedView(Uint32Array), // 9 firstSegment
      new CachedView(Uint32Array), // 10 segmentCount
    ];

    const world = this;
    this._creaturesProxy = {
      get count() {
        return world._alive() ? world._ex.vita_creatures_count(world._handle) >>> 0 : 0;
      },
      get length() {
        return this.count;
      },
      get id() {
        return world._col(0);
      },
      get species() {
        return world._col(1);
      },
      get x() {
        return world._col(2);
      },
      get y() {
        return world._col(3);
      },
      get vx() {
        return world._col(4);
      },
      get vy() {
        return world._col(5);
      },
      get energy() {
        return world._col(6);
      },
      get age() {
        return world._col(7);
      },
      get generation() {
        return world._col(8);
      },
      get firstSegment() {
        return world._col(9);
      },
      get segmentCount() {
        return world._col(10);
      },
    };
  }

  _alive() {
    return this._handle !== 0;
  }

  _col(colIdx) {
    if (!this._alive()) return this._colCaches[colIdx].get(this._ex.memory, 0, 0);
    const count = this._ex.vita_creatures_count(this._handle) >>> 0;
    const ptr = this._ex.vita_creatures_col_ptr(this._handle, colIdx) >>> 0;
    return this._colCaches[colIdx].get(this._ex.memory, ptr, count);
  }

  /** Advance the simulation by n steps (default 1). */
  step(n = 1) {
    if (!this._alive()) return;
    const count = Number(n);
    if (!Number.isFinite(count) || count <= 0) return;
    this._ex.vita_step(this._handle, Math.min(Math.trunc(count), 250_000) >>> 0);
  }

  /** Current simulation step count. */
  get time() {
    return this._alive() ? this._ex.vita_time(this._handle) : 0;
  }

  /** Read or patch laws live. Returns the clamped laws object. */
  laws(patch) {
    if (!this._alive()) return {};
    const patchStr = patch !== undefined ? toJsonString(patch) : "";
    const len = withWasmString(this._ex, patchStr, (ptr, l) =>
      this._ex.vita_laws(this._handle, ptr, l),
    );
    const text = readOutString(this._ex, len);
    return text ? JSON.parse(text) : {};
  }

  /**
   * Flat Float32Array view: 10 floats per segment
   * [x, y, radius, angle, kind, hue, energy, creatureIndex, parent, flex].
   * `parent` is the parent segment index in this same view (-1 for a root).
   * `flex` is the live muscle activation in [-1, 1].
   * Always survives WebAssembly memory growth.
   */
  get segments() {
    if (!this._alive()) return this._segCache.get(this._ex.memory, 0, 0);
    const ptr = this._ex.vita_segments_ptr(this._handle) >>> 0;
    const len = this._ex.vita_segments_len(this._handle) >>> 0;
    return this._segCache.get(this._ex.memory, ptr, len);
  }

  /** Typed-array views for living creatures (survives WebAssembly memory growth). */
  get creatures() {
    return this._creaturesProxy;
  }

  /** Return `{ data: Float32Array, width, height }` for "light", "nutrient", "waste", "flowX", or "flowY". */
  field(name) {
    if (!this._alive()) return null;
    const id = FIELD_IDS[name];
    if (id === undefined) return null;
    const width = this._ex.vita_field_width(this._handle) >>> 0;
    const height = this._ex.vita_field_height(this._handle) >>> 0;
    const ptr = this._ex.vita_field_ptr(this._handle, id) >>> 0;
    let cache = this._fieldCaches.get(id);
    if (!cache) {
      cache = new CachedView(Float32Array);
      this._fieldCaches.set(id, cache);
    }
    const data = cache.get(this._ex.memory, ptr, width * height);
    return { data, width, height };
  }

  /** List living and notable ancestral species. */
  species() {
    if (!this._alive()) return [];
    const len = this._ex.vita_species(this._handle) >>> 0;
    const text = readOutString(this._ex, len);
    return text ? JSON.parse(text) : [];
  }

  /** Drain births, deaths, kills, new species, extinctions, and milestones since last call. */
  events() {
    if (!this._alive()) return [];
    const len = this._ex.vita_events(this._handle) >>> 0;
    const text = readOutString(this._ex, len);
    return text ? JSON.parse(text) : [];
  }

  /** Spawn a creature from a genome object/JSON string at (x, y). Returns creature index or -1. */
  spawn(genome, x, y) {
    if (!this._alive()) return -1;
    const str = toJsonString(genome);
    return withWasmString(this._ex, str, (ptr, len) =>
      this._ex.vita_spawn(this._handle, ptr, len, safeF32(x, NaN), safeF32(y, NaN)),
    );
  }

  /** Kill creature at index i. Returns true if removed. */
  kill(i) {
    if (!this._alive()) return false;
    const idx = safeI32(i);
    if (idx < 0) return false;
    return this._ex.vita_kill(this._handle, idx) !== 0;
  }

  /** Apply an impulse (fx, fy) to creature at index i. */
  push(i, fx, fy) {
    if (!this._alive()) return false;
    const idx = safeI32(i);
    if (idx < 0) return false;
    return this._ex.vita_push(this._handle, idx, safeF32(fx, NaN), safeF32(fy, NaN)) !== 0;
  }

  /** Deposit nutrient detritus at (x, y). */
  feed(x, y, amount) {
    if (!this._alive()) return;
    this._ex.vita_feed(this._handle, safeF32(x, NaN), safeF32(y, NaN), safeF32(amount, 0));
  }

  /** Stir water velocity around (x, y) by (dx, dy). */
  stir(x, y, dx, dy) {
    if (!this._alive()) return;
    this._ex.vita_stir(
      this._handle,
      safeF32(x, NaN),
      safeF32(y, NaN),
      safeF32(dx, 0),
      safeF32(dy, 0),
    );
  }

  /** Return creature index at (x, y), or -1 if none. */
  pick(x, y) {
    if (!this._alive()) return -1;
    return this._ex.vita_pick(this._handle, safeF32(x, NaN), safeF32(y, NaN));
  }

  /** Inspect creature at index i: readable genome, senses, and motor outputs, or null. */
  inspect(i) {
    if (!this._alive()) return null;
    const idx = safeI32(i);
    if (idx < 0) return null;
    const len = this._ex.vita_inspect(this._handle, idx) >>> 0;
    if (!len) return null;
    const text = readOutString(this._ex, len);
    return text ? JSON.parse(text) : null;
  }

  /** Capture a versioned binary snapshot that restores the exact future. */
  snapshot() {
    if (!this._alive()) return new Uint8Array(0);
    const len = this._ex.vita_snapshot(this._handle) >>> 0;
    return readOutBytes(this._ex, len);
  }

  /** 64-bit deterministic state digest as BigInt. */
  stateHash() {
    if (!this._alive()) return 0n;
    const lo = BigInt(this._ex.vita_state_hash_lo(this._handle) >>> 0);
    const hi = BigInt(this._ex.vita_state_hash_hi(this._handle) >>> 0);
    return lo | (hi << 32n);
  }

  /** Release this world handle inside WebAssembly memory. */
  destroy() {
    if (this._handle !== 0) {
      this._ex.vita_destroy(this._handle);
      this._handle = 0;
    }
  }
}

export const Vita = {
  SEGMENT_STRIDE: 10,

  /** Create a new world seeded with the founding cell. */
  async create({ seed = 1, laws = null, wasm = null } = {}) {
    const instance = await getInstance(wasm);
    const ex = instance.exports;
    const [lo, hi] = splitSeed(seed);
    const lawsStr = toJsonString(laws);
    const handle = withWasmString(ex, lawsStr, (ptr, len) => ex.vita_create(lo, hi, ptr, len));
    if (!handle) {
      throw new Error("Vita: unable to create world (handle limit reached)");
    }
    return new VitaWorld(instance, handle);
  },

  /**
   * Restore a world from a snapshot Uint8Array/ArrayBuffer, optionally overriding laws.
   * Throws a regular Error (without trapping WebAssembly) if the snapshot is corrupt or truncated.
   */
  async restore(bytes, laws = null, { wasm = null } = {}) {
    const instance = await getInstance(wasm);
    const ex = instance.exports;
    const raw =
      bytes instanceof Uint8Array
        ? bytes
        : bytes instanceof ArrayBuffer
          ? new Uint8Array(bytes)
          : ArrayBuffer.isView(bytes)
            ? new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength)
            : null;
    if (!raw || raw.byteLength === 0) {
      throw new Error("Vita: empty or invalid snapshot bytes");
    }
    const lawsStr = toJsonString(laws);
    const handle = withWasmBytes(ex, raw, (bPtr, bLen) =>
      withWasmString(ex, lawsStr, (lPtr, lLen) => ex.vita_restore(bPtr, bLen, lPtr, lLen)),
    );
    if (!handle) {
      throw new Error("Vita: corrupt, truncated, or unsupported snapshot");
    }
    return new VitaWorld(instance, handle);
  },
};

export default Vita;
