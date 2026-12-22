//! Raw WebAssembly C-ABI exports (no wasm-bindgen).
//!
//! Uses a multi-world handle table so several live dishes (e.g. a litter of 3)
//! can run simultaneously. All inputs are bounds-checked and sanitized so hostile
//! calls from the page never trap the WASM engine.

use std::cell::RefCell;

use crate::laws::Laws;
use crate::snapshot::{decode_snapshot, encode_snapshot};
use crate::world::World;

const MAX_WORLDS: usize = 64;
const MAX_ALLOC: usize = 32 * 1024 * 1024;

struct State {
    worlds: Vec<Option<Box<World>>>,
    out_buf: Vec<u8>,
}

impl State {
    fn new() -> Self {
        Self {
            worlds: Vec::new(),
            out_buf: Vec::new(),
        }
    }

    fn insert(&mut self, world: World) -> u32 {
        for (i, slot) in self.worlds.iter_mut().enumerate() {
            if slot.is_none() {
                *slot = Some(Box::new(world));
                return (i + 1) as u32;
            }
        }
        if self.worlds.len() >= MAX_WORLDS {
            return 0;
        }
        self.worlds.push(Some(Box::new(world)));
        self.worlds.len() as u32
    }

    fn get(&self, handle: u32) -> Option<&World> {
        let idx = handle.checked_sub(1)? as usize;
        self.worlds.get(idx)?.as_deref()
    }

    fn get_mut(&mut self, handle: u32) -> Option<&mut World> {
        let idx = handle.checked_sub(1)? as usize;
        self.worlds.get_mut(idx)?.as_deref_mut()
    }

    fn set_out_bytes(&mut self, bytes: Vec<u8>) -> u32 {
        self.out_buf = bytes;
        self.out_buf.len() as u32
    }

    fn set_out_str(&mut self, s: String) -> u32 {
        self.set_out_bytes(s.into_bytes())
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::new());
}

unsafe fn slice_from_raw<'a>(ptr: *const u8, len: u32) -> Option<&'a [u8]> {
    let n = len as usize;
    if n == 0 {
        return Some(&[]);
    }
    if ptr.is_null() || n > MAX_ALLOC {
        return None;
    }
    Some(unsafe { core::slice::from_raw_parts(ptr, n) })
}

/// Allocate `len` bytes in WASM linear memory (caller frees with `vita_dealloc`).
#[unsafe(no_mangle)]
pub extern "C" fn vita_alloc(len: u32) -> *mut u8 {
    let n = len as usize;
    if n == 0 || n > MAX_ALLOC {
        return core::ptr::null_mut();
    }
    let mut buf = Vec::<u8>::with_capacity(n);
    let ptr = buf.as_mut_ptr();
    core::mem::forget(buf);
    ptr
}

/// Free a buffer previously returned by `vita_alloc`.
///
/// # Safety
/// `ptr` must have been returned by `vita_alloc(len)` and not already freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vita_dealloc(ptr: *mut u8, len: u32) {
    let n = len as usize;
    if ptr.is_null() || n == 0 || n > MAX_ALLOC {
        return;
    }
    unsafe {
        let _ = Vec::from_raw_parts(ptr, 0, n);
    }
}

/// Pointer to the shared output buffer (populated by JSON/snapshot calls).
#[unsafe(no_mangle)]
pub extern "C" fn vita_out_ptr() -> *const u8 {
    STATE.with(|st| st.borrow().out_buf.as_ptr())
}

/// Length in bytes of the shared output buffer.
#[unsafe(no_mangle)]
pub extern "C" fn vita_out_len() -> u32 {
    STATE.with(|st| st.borrow().out_buf.len() as u32)
}

/// Create a new world from 64-bit seed (split into lo/hi u32 for clean JS interop) and optional laws JSON.
/// Returns handle > 0 on success, 0 on failure.
///
/// # Safety
/// If `laws_len > 0`, `laws_ptr` must point to `laws_len` valid bytes in linear memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vita_create(
    seed_lo: u32,
    seed_hi: u32,
    laws_ptr: *const u8,
    laws_len: u32,
) -> u32 {
    let seed = (seed_lo as u64) | ((seed_hi as u64) << 32);
    let laws_str = unsafe { slice_from_raw(laws_ptr, laws_len) }
        .and_then(|b| core::str::from_utf8(b).ok())
        .unwrap_or("");
    let laws = Laws::from_json_lenient(laws_str);
    let world = World::new(seed, laws);
    STATE.with(|st| st.borrow_mut().insert(world))
}

/// Destroy a world handle and free its memory.
#[unsafe(no_mangle)]
pub extern "C" fn vita_destroy(handle: u32) {
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        if let Some(idx) = handle.checked_sub(1).map(|i| i as usize)
            && let Some(slot) = st.worlds.get_mut(idx)
        {
            *slot = None;
        }
    });
}

/// Advance the world by `steps` ticks.
#[unsafe(no_mangle)]
pub extern "C" fn vita_step(handle: u32, steps: u32) {
    STATE.with(|st| {
        if let Some(w) = st.borrow_mut().get_mut(handle) {
            w.step(steps);
        }
    });
}

/// Current simulation step as f64 (exact up to 2^53).
#[unsafe(no_mangle)]
pub extern "C" fn vita_time(handle: u32) -> f64 {
    STATE.with(|st| {
        st.borrow()
            .get(handle)
            .map(|w| w.time as f64)
            .unwrap_or(0.0)
    })
}

/// Patch laws if `len > 0`, and write the resulting clamped laws JSON into `out_buf`.
///
/// # Safety
/// If `patch_len > 0`, `patch_ptr` must point to `patch_len` valid bytes in linear memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vita_laws(handle: u32, patch_ptr: *const u8, patch_len: u32) -> u32 {
    let patch = unsafe { slice_from_raw(patch_ptr, patch_len) }
        .and_then(|b| core::str::from_utf8(b).ok())
        .unwrap_or("");
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        let json = match st.get_mut(handle) {
            Some(w) => {
                if !patch.is_empty() {
                    w.patch_laws_json(patch);
                }
                w.laws.to_json()
            }
            None => return 0,
        };
        st.set_out_str(json)
    })
}

// --- Zero-copy typed-array view exports ---

#[unsafe(no_mangle)]
pub extern "C" fn vita_segments_ptr(handle: u32) -> *const f32 {
    STATE.with(|st| {
        st.borrow()
            .get(handle)
            .map(|w| w.exports.segments.as_ptr())
            .unwrap_or(core::ptr::null())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vita_segments_len(handle: u32) -> u32 {
    STATE.with(|st| {
        st.borrow()
            .get(handle)
            .map(|w| w.exports.segments.len() as u32)
            .unwrap_or(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vita_creatures_count(handle: u32) -> u32 {
    STATE.with(|st| {
        st.borrow()
            .get(handle)
            .map(|w| w.exports.c_id.len() as u32)
            .unwrap_or(0)
    })
}

/// Return pointer to creature SoA column by id:
/// 0=id(u32), 1=species(u32), 2=x(f32), 3=y(f32), 4=vx(f32), 5=vy(f32),
/// 6=energy(f32), 7=age(u32), 8=generation(u32), 9=first_segment(u32), 10=segment_count(u32).
#[unsafe(no_mangle)]
pub extern "C" fn vita_creatures_col_ptr(handle: u32, col: u32) -> *const u8 {
    STATE.with(|st| {
        let st = st.borrow();
        let Some(w) = st.get(handle) else {
            return core::ptr::null();
        };
        let ex = &w.exports;
        match col {
            0 => ex.c_id.as_ptr() as *const u8,
            1 => ex.c_species.as_ptr() as *const u8,
            2 => ex.c_x.as_ptr() as *const u8,
            3 => ex.c_y.as_ptr() as *const u8,
            4 => ex.c_vx.as_ptr() as *const u8,
            5 => ex.c_vy.as_ptr() as *const u8,
            6 => ex.c_energy.as_ptr() as *const u8,
            7 => ex.c_age.as_ptr() as *const u8,
            8 => ex.c_generation.as_ptr() as *const u8,
            9 => ex.c_first_segment.as_ptr() as *const u8,
            10 => ex.c_segment_count.as_ptr() as *const u8,
            _ => core::ptr::null(),
        }
    })
}

/// Field grid pointer by id: 0=light, 1=nutrient, 2=waste, 3=flow_x, 4=flow_y.
#[unsafe(no_mangle)]
pub extern "C" fn vita_field_ptr(handle: u32, field_id: u32) -> *const f32 {
    STATE.with(|st| {
        let st = st.borrow();
        let Some(w) = st.get(handle) else {
            return core::ptr::null();
        };
        match field_id {
            0 => w.fields.light.as_ptr(),
            1 => w.fields.nutrient.as_ptr(),
            2 => w.fields.waste.as_ptr(),
            3 => w.fields.flow_x.as_ptr(),
            4 => w.fields.flow_y.as_ptr(),
            _ => core::ptr::null(),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vita_field_width(handle: u32) -> u32 {
    STATE.with(|st| {
        st.borrow()
            .get(handle)
            .map(|w| w.fields.width as u32)
            .unwrap_or(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vita_field_height(handle: u32) -> u32 {
    STATE.with(|st| {
        st.borrow()
            .get(handle)
            .map(|w| w.fields.height as u32)
            .unwrap_or(0)
    })
}

// --- JSON & interaction exports ---

#[unsafe(no_mangle)]
pub extern "C" fn vita_species(handle: u32) -> u32 {
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        let json = match st.get(handle) {
            Some(w) => serde_json::to_string(&w.species()).unwrap_or_else(|_| "[]".to_string()),
            None => return 0,
        };
        st.set_out_str(json)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vita_events(handle: u32) -> u32 {
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        let json = match st.get_mut(handle) {
            Some(w) => {
                let evs = w.drain_events();
                serde_json::to_string(&evs).unwrap_or_else(|_| "[]".to_string())
            }
            None => return 0,
        };
        st.set_out_str(json)
    })
}

/// Spawn a creature from a genome JSON buffer at `(x, y)`.
///
/// # Safety
/// If `genome_len > 0`, `genome_ptr` must point to `genome_len` valid bytes in linear memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vita_spawn(
    handle: u32,
    genome_ptr: *const u8,
    genome_len: u32,
    x: f32,
    y: f32,
) -> i32 {
    let json = unsafe { slice_from_raw(genome_ptr, genome_len) }
        .and_then(|b| core::str::from_utf8(b).ok())
        .unwrap_or("");
    STATE.with(|st| {
        st.borrow_mut()
            .get_mut(handle)
            .map(|w| w.spawn_json(json, x, y))
            .unwrap_or(-1)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vita_kill(handle: u32, index: i32) -> u32 {
    if index < 0 {
        return 0;
    }
    STATE.with(|st| {
        u32::from(
            st.borrow_mut()
                .get_mut(handle)
                .map(|w| w.kill(index as usize))
                .unwrap_or(false),
        )
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vita_push(handle: u32, index: i32, fx: f32, fy: f32) -> u32 {
    if index < 0 {
        return 0;
    }
    STATE.with(|st| {
        u32::from(
            st.borrow_mut()
                .get_mut(handle)
                .map(|w| w.push(index as usize, fx, fy))
                .unwrap_or(false),
        )
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vita_feed(handle: u32, x: f32, y: f32, amount: f32) {
    STATE.with(|st| {
        if let Some(w) = st.borrow_mut().get_mut(handle) {
            w.feed(x, y, amount);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn vita_stir(handle: u32, x: f32, y: f32, dx: f32, dy: f32) {
    STATE.with(|st| {
        if let Some(w) = st.borrow_mut().get_mut(handle) {
            w.stir(x, y, dx, dy);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn vita_pick(handle: u32, x: f32, y: f32) -> i32 {
    STATE.with(|st| st.borrow().get(handle).map(|w| w.pick(x, y)).unwrap_or(-1))
}

#[unsafe(no_mangle)]
pub extern "C" fn vita_inspect(handle: u32, index: i32) -> u32 {
    if index < 0 {
        return 0;
    }
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        let json = match st.get(handle).and_then(|w| w.inspect(index as usize)) {
            Some(info) => serde_json::to_string(&info).unwrap_or_else(|_| "null".to_string()),
            None => return 0,
        };
        st.set_out_str(json)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vita_snapshot(handle: u32) -> u32 {
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        let bytes = match st.get(handle) {
            Some(w) => encode_snapshot(w),
            None => return 0,
        };
        st.set_out_bytes(bytes)
    })
}

/// Restore a world from a versioned snapshot. Returns handle > 0 on success, 0 on invalid snapshot.
///
/// # Safety
/// Non-zero lengths must point to valid byte ranges in linear memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vita_restore(
    bytes_ptr: *const u8,
    bytes_len: u32,
    laws_ptr: *const u8,
    laws_len: u32,
) -> u32 {
    let Some(bytes) = (unsafe { slice_from_raw(bytes_ptr, bytes_len) }) else {
        return 0;
    };
    let patch = unsafe { slice_from_raw(laws_ptr, laws_len) }
        .and_then(|b| core::str::from_utf8(b).ok())
        .filter(|s| !s.trim().is_empty());
    let Some(world) = decode_snapshot(bytes, patch) else {
        return 0;
    };
    STATE.with(|st| st.borrow_mut().insert(world))
}

/// 64-bit state hash (low 32 bits) for determinism verification.
#[unsafe(no_mangle)]
pub extern "C" fn vita_state_hash_lo(handle: u32) -> u32 {
    STATE.with(|st| {
        st.borrow()
            .get(handle)
            .map(|w| w.state_hash() as u32)
            .unwrap_or(0)
    })
}

/// 64-bit state hash (high 32 bits) for determinism verification.
#[unsafe(no_mangle)]
pub extern "C" fn vita_state_hash_hi(handle: u32) -> u32 {
    STATE.with(|st| {
        st.borrow()
            .get(handle)
            .map(|w| (w.state_hash() >> 32) as u32)
            .unwrap_or(0)
    })
}
