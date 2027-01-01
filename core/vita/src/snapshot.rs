//! Versioned binary snapshot format with CRC-32 integrity and strict bounds checking.
//!
//! Restores exact simulation state so future evolution is bit-for-bit identical,
//! while rejecting truncated, corrupted, or hostile inputs without trapping.

use crate::fields::{Fields, MAX_GRID, MIN_GRID};
use crate::genome::{
    BRAIN_INPUTS, BRAIN_OUTPUTS, BrainGenome, Genome, MAX_HIDDEN, MIN_HIDDEN, MIN_TAPER_RADIUS,
    SegmentGene, SegmentKind,
};
use crate::laws::Laws;
use crate::math::{Rng, crc32};
use crate::physics::PhysicsScratch;
use crate::species::{Ecology, MAX_STORED_SPECIES, Milestones, SpeciesRecord, SpeciesTraits};
use crate::world::{Creature, ExportBuffers, Segment, World};

pub const SNAPSHOT_MAGIC: &[u8; 4] = b"VITA";
pub const SNAPSHOT_VERSION: u32 = 2;
const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;
const MAX_SNAPSHOT_CREATURES: usize = 8192;
const MAX_SNAPSHOT_SPECIES: usize = MAX_SNAPSHOT_CREATURES + MAX_STORED_SPECIES * 2;
const MAX_SNAPSHOT_SEGMENTS: usize = 64;

struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(64 * 1024),
        }
    }
    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    fn i8(&mut self, v: i8) {
        self.buf.push(v as u8);
    }
    fn i16(&mut self, v: i16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_bits().to_le_bytes());
    }
    fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.buf.extend_from_slice(b);
    }
    fn opt_u64(&mut self, v: Option<u64>) {
        match v {
            Some(x) => {
                self.u8(1);
                self.u64(x);
            }
            None => self.u8(0),
        }
    }
    fn f32_slice(&mut self, s: &[f32]) {
        self.u32(s.len() as u32);
        for &v in s {
            self.f32(v);
        }
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        if end > self.data.len() {
            return None;
        }
        let s = &self.data[self.pos..end];
        self.pos = end;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn i8(&mut self) -> Option<i8> {
        Some(self.u8()? as i8)
    }
    fn i16(&mut self) -> Option<i16> {
        let b = self.take(2)?;
        Some(i16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Option<u32> {
        let b = self.take(4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u64(&mut self) -> Option<u64> {
        let b = self.take(8)?;
        Some(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }
    fn f32(&mut self) -> Option<f32> {
        let v = f32::from_bits(self.u32()?);
        if v.is_finite() { Some(v) } else { None }
    }
    fn bytes_bounded(&mut self, max_len: usize) -> Option<&'a [u8]> {
        let len = self.u32()? as usize;
        if len > max_len {
            return None;
        }
        self.take(len)
    }
    fn opt_u64(&mut self) -> Option<Option<u64>> {
        match self.u8()? {
            0 => Some(None),
            1 => Some(Some(self.u64()?)),
            _ => None,
        }
    }
    fn f32_vec_exact(&mut self, expected: usize) -> Option<Vec<f32>> {
        let len = self.u32()? as usize;
        if len != expected {
            return None;
        }
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(self.f32()?);
        }
        Some(out)
    }
}

fn write_genome(w: &mut Writer, g: &Genome) {
    w.f32(g.hue);
    w.f32(g.hue_shift);
    w.f32(g.child_share);
    w.u32(g.segments.len() as u32);
    for s in &g.segments {
        w.u8(s.parent);
        w.u8(s.kind as u8);
        w.f32(s.radius);
        w.f32(s.angle);
        w.f32(s.spacing);
        w.f32(s.stiffness);
        w.u8(s.muscle_channel);
        w.f32(s.muscle_gain);
        w.u8(u8::from(s.mirror));
        w.i8(s.mirror_phase);
        w.u8(s.repeat);
        w.f32(s.scale);
        w.f32(s.bend);
        w.u8(s.radial);
        w.u8(u8::from(s.repeat_on));
    }
    w.u8(g.brain.hidden);
    w.f32_slice(&g.brain.leak);
    w.f32_slice(&g.brain.bias);
    w.f32_slice(&g.brain.w_in);
    w.f32_slice(&g.brain.w_rec);
    w.f32_slice(&g.brain.w_out);
    w.f32_slice(&g.brain.out_bias);
}

fn read_genome(r: &mut Reader<'_>, max_segments: usize, version: u32) -> Option<(Genome, bool)> {
    let hue = r.f32()?;
    let hue_shift = r.f32()?;
    let child_share = r.f32()?;
    let n_seg = r.u32()? as usize;
    if n_seg == 0 || n_seg > MAX_SNAPSHOT_SEGMENTS {
        return None;
    }
    let mut radial_repaired = false;
    let mut segments = Vec::with_capacity(n_seg);
    for idx in 0..n_seg {
        let parent = r.u8()?;
        let kind = SegmentKind::from_u8(r.u8()?);
        let radius = r.f32()?;
        let angle = r.f32()?;
        let spacing = r.f32()?;
        let stiffness = r.f32()?;
        let muscle_channel = r.u8()?;
        let muscle_gain = r.f32()?;
        let mirror = r.u8()? != 0;
        let mirror_phase = r.i8()?;
        let (repeat, scale, bend, radial, repeat_on) = if version >= 2 {
            (r.u8()?, r.f32()?, r.f32()?, r.u8()?, r.u8()? != 0)
        } else {
            (1, 0.85, 0.0, 1, false)
        };
        if idx > 0 && radial == 4 {
            radial_repaired = true;
        }
        segments.push(SegmentGene {
            parent,
            kind,
            radius,
            angle,
            spacing,
            stiffness,
            muscle_channel,
            muscle_gain,
            mirror,
            mirror_phase,
            repeat,
            scale,
            bend,
            radial,
            repeat_on,
        });
    }
    let hidden = r.u8()? as usize;
    if !(MIN_HIDDEN..=MAX_HIDDEN).contains(&hidden) {
        return None;
    }
    let leak = r.f32_vec_exact(hidden)?;
    let bias = r.f32_vec_exact(hidden)?;
    let w_in = r.f32_vec_exact(hidden * BRAIN_INPUTS)?;
    let w_rec = r.f32_vec_exact(hidden * hidden)?;
    let w_out = r.f32_vec_exact(BRAIN_OUTPUTS * hidden)?;
    let out_bias = r.f32_vec_exact(BRAIN_OUTPUTS)?;

    let mut g = Genome {
        segments,
        brain: BrainGenome {
            hidden: hidden as u8,
            leak,
            bias,
            w_in,
            w_rec,
            w_out,
            out_bias,
        },
        hue,
        hue_shift,
        child_share,
    };
    g.sanitize(max_segments);
    Some((g, radial_repaired))
}

/// Encode the entire world into a versioned, checksummed binary snapshot.
pub fn encode_snapshot(world: &World) -> Vec<u8> {
    let mut w = Writer::new();
    w.buf.extend_from_slice(SNAPSHOT_MAGIC);
    w.u32(SNAPSHOT_VERSION);

    // Core counters & RNG
    w.u64(world.seed);
    w.u64(world.time);
    for word in world.rng.state() {
        w.u64(word);
    }
    w.u32(world.next_creature_id);
    w.u64(world.total_births);
    w.u64(world.total_deaths);
    w.u64(world.total_kills);
    w.u8(u8::from(world.neutral_control));

    // Laws as UTF-8 JSON (forward-compatible across law additions!)
    let laws_json = world.laws.to_json();
    w.bytes(laws_json.as_bytes());

    // Fields
    w.u32(world.fields.width as u32);
    w.u32(world.fields.height as u32);
    w.f32(world.fields.light_phase);
    w.f32_slice(&world.fields.light);
    w.f32_slice(&world.fields.nutrient);
    w.f32_slice(&world.fields.waste);
    w.f32_slice(&world.fields.flow_x);
    w.f32_slice(&world.fields.flow_y);

    // Milestones
    let m = &world.ecology.milestones;
    w.opt_u64(m.first_division);
    w.opt_u64(m.first_leaf);
    w.opt_u64(m.first_mouth);
    w.opt_u64(m.first_tail);
    w.opt_u64(m.first_used_tail);
    w.opt_u64(m.first_predator);
    w.opt_u64(m.first_eye);
    w.opt_u64(m.first_spike);
    w.opt_u64(m.first_shell);
    w.opt_u64(m.first_store);

    // Species table (cap matches decode_snapshot's MAX_SNAPSHOT_SPECIES so Vita always reads what it writes)
    w.u32(world.ecology.next_species_id);
    let species_to_write: Vec<&SpeciesRecord> =
        if world.ecology.species.len() <= MAX_SNAPSHOT_SPECIES {
            world.ecology.species.iter().collect()
        } else {
            let mut living: Vec<&SpeciesRecord> = world
                .ecology
                .species
                .iter()
                .filter(|s| s.population > 0)
                .collect();
            let mut extinct: Vec<&SpeciesRecord> = world
                .ecology
                .species
                .iter()
                .filter(|s| s.population == 0)
                .collect();
            extinct.sort_by_key(|a| core::cmp::Reverse(a.peak_population));
            living.extend(extinct);
            living.truncate(MAX_SNAPSHOT_SPECIES);
            living
        };
    w.u32(species_to_write.len() as u32);
    for sp in species_to_write {
        w.u32(sp.id);
        w.u32(sp.parent);
        w.u64(sp.first_seen);
        w.opt_u64(sp.extinct_at);
        w.u32(sp.population);
        w.u32(sp.peak_population);
        w.bytes(sp.name.as_bytes());
        write_genome(&mut w, &sp.founder);
    }

    // Creatures
    w.u32(world.creatures.len() as u32);
    for c in &world.creatures {
        w.u32(c.id);
        w.u32(c.species);
        w.u32(c.generation);
        w.u32(c.age);
        w.u32(c.repro_cooldown);
        w.f32(c.growth);
        w.f32(c.energy);
        w.f32(c.cx);
        w.f32(c.cy);
        w.f32(c.vx);
        w.f32(c.vy);
        w.f32(c.touch_other);
        w.f32(c.touch_kin);
        w.f32(c.bend_sense);
        match c.last_attacker {
            Some((kid, ksp, kstep)) => {
                w.u8(1);
                w.u32(kid);
                w.u32(ksp);
                w.u64(kstep);
            }
            None => w.u8(0),
        }
        write_genome(&mut w, &c.genome);
        w.f32_slice(&c.hidden);
        for &v in &c.senses {
            w.f32(v);
        }
        for &v in &c.motor {
            w.f32(v);
        }
        w.u32(c.segs.len() as u32);
        for s in &c.segs {
            w.i16(s.parent);
            w.u8(s.kind as u8);
            w.f32(s.x);
            w.f32(s.y);
            w.f32(s.vx);
            w.f32(s.vy);
            w.f32(s.angle);
            w.f32(s.omega);
            w.f32(s.base_radius);
            w.f32(s.rest_angle);
            w.f32(s.spacing);
            w.f32(s.stiffness);
            w.u8(s.muscle_channel);
            w.f32(s.muscle_gain);
            w.f32(s.flex);
            w.f32(s.hue_offset);
        }
    }

    // Append IEEE CRC-32 footer
    let checksum = crc32(&w.buf);
    w.u32(checksum);
    w.buf
}

/// Decode a snapshot, optionally applying a laws override patch.
/// Returns `None` on any corruption, truncation, bad magic, bad checksum, or hostile lengths.
pub fn decode_snapshot(bytes: &[u8], laws_patch: Option<&str>) -> Option<World> {
    if bytes.len() < 12 || bytes.len() > MAX_SNAPSHOT_BYTES {
        return None;
    }
    let payload_len = bytes.len() - 4;
    let stored_crc = u32::from_le_bytes([
        bytes[payload_len],
        bytes[payload_len + 1],
        bytes[payload_len + 2],
        bytes[payload_len + 3],
    ]);
    if crc32(&bytes[..payload_len]) != stored_crc {
        return None;
    }

    let mut r = Reader::new(&bytes[..payload_len]);
    if r.take(4)? != SNAPSHOT_MAGIC {
        return None;
    }
    let version = r.u32()?;
    if version != 1 && version != SNAPSHOT_VERSION {
        return None;
    }

    let seed = r.u64()?;
    let time = r.u64()?;
    let rng_state = [r.u64()?, r.u64()?, r.u64()?, r.u64()?];
    let next_creature_id = r.u32()?;
    let total_births = r.u64()?;
    let total_deaths = r.u64()?;
    let total_kills = r.u64()?;
    let neutral_control = r.u8()? != 0;

    let laws_bytes = r.bytes_bounded(64 * 1024)?;
    let laws_str = core::str::from_utf8(laws_bytes).ok()?;
    let laws = Laws::from_json_lenient(laws_str);

    // Fields
    let fw = r.u32()? as usize;
    let fh = r.u32()? as usize;
    if !(MIN_GRID..=MAX_GRID).contains(&fw) || !(MIN_GRID..=MAX_GRID).contains(&fh) {
        return None;
    }
    let grid_len = fw.checked_mul(fh)?;
    let light_phase = r.f32()?;
    let light = r.f32_vec_exact(grid_len)?;
    let nutrient = r.f32_vec_exact(grid_len)?;
    let waste = r.f32_vec_exact(grid_len)?;
    let flow_x = r.f32_vec_exact(grid_len)?;
    let flow_y = r.f32_vec_exact(grid_len)?;

    let mut fields = Fields::new(&laws);
    fields.width = fw;
    fields.height = fh;
    fields.update_dimensions(&laws);
    fields.light_phase = light_phase;
    fields.light = light;
    fields.nutrient = nutrient;
    fields.waste = waste;
    fields.flow_x = flow_x;
    fields.flow_y = flow_y;
    fields.shade = vec![0.0; grid_len];

    // Milestones
    let milestones = Milestones {
        first_division: r.opt_u64()?,
        first_leaf: r.opt_u64()?,
        first_mouth: r.opt_u64()?,
        first_tail: r.opt_u64()?,
        first_used_tail: r.opt_u64()?,
        first_predator: r.opt_u64()?,
        first_eye: r.opt_u64()?,
        first_spike: r.opt_u64()?,
        first_shell: r.opt_u64()?,
        first_store: r.opt_u64()?,
    };

    // Species
    let next_species_id = r.u32()?;
    let n_species = r.u32()? as usize;
    if n_species > MAX_SNAPSHOT_SPECIES {
        return None;
    }
    let mut species = Vec::with_capacity(n_species);
    for _ in 0..n_species {
        let id = r.u32()?;
        let parent = r.u32()?;
        let first_seen = r.u64()?;
        let extinct_at = r.opt_u64()?;
        let population = r.u32()?;
        let peak_population = r.u32()?;
        let name_bytes = r.bytes_bounded(64)?;
        let name = core::str::from_utf8(name_bytes).ok()?.to_string();
        let (founder, _) = read_genome(&mut r, laws.max_segments as usize, version)?;
        species.push(SpeciesRecord {
            id,
            name,
            parent,
            first_seen,
            extinct_at,
            population,
            peak_population,
            founder,
            traits: SpeciesTraits::default(),
        });
    }

    // Creatures
    let n_creatures = r.u32()? as usize;
    if n_creatures > MAX_SNAPSHOT_CREATURES {
        return None;
    }
    let mut creatures = Vec::with_capacity(n_creatures);
    for _ in 0..n_creatures {
        let id = r.u32()?;
        let sp = r.u32()?;
        let generation = r.u32()?;
        let age = r.u32()?;
        let repro_cooldown = r.u32()?;
        let growth = r.f32()?.clamp(0.2, 1.0);
        let energy = r.f32()?.max(0.0);
        let cx = r.f32()?;
        let cy = r.f32()?;
        let vx = r.f32()?;
        let vy = r.f32()?;
        let touch_other = r.f32()?;
        let touch_kin = r.f32()?;
        let bend_sense = r.f32()?;
        let last_attacker = match r.u8()? {
            0 => None,
            1 => Some((r.u32()?, r.u32()?, r.u64()?)),
            _ => return None,
        };
        let (genome, radial_repaired) = read_genome(&mut r, laws.max_segments as usize, version)?;
        let hidden = r.f32_vec_exact(genome.brain.hidden as usize)?;
        let mut senses = [0.0_f32; BRAIN_INPUTS];
        for v in &mut senses {
            *v = r.f32()?;
        }
        let mut motor = [0.0_f32; BRAIN_OUTPUTS];
        for v in &mut motor {
            *v = r.f32()?;
        }
        let n_seg = r.u32()? as usize;
        if n_seg == 0 || n_seg > MAX_SNAPSHOT_SEGMENTS {
            return None;
        }
        let mut segs = Vec::with_capacity(n_seg);
        let mut has_eye = false;
        let mut has_shell = false;
        let mut has_weapon = false;
        let mut has_tail = false;
        for _ in 0..n_seg {
            let parent = r.i16()?;
            let kind = SegmentKind::from_u8(r.u8()?);
            match kind {
                SegmentKind::Eye => has_eye = true,
                SegmentKind::Shell => has_shell = true,
                SegmentKind::Mouth | SegmentKind::Spike => has_weapon = true,
                SegmentKind::Tail => has_tail = true,
                _ => {}
            }
            let x = r.f32()?;
            let y = r.f32()?;
            let svx = r.f32()?;
            let svy = r.f32()?;
            let angle = r.f32()?;
            let omega = r.f32()?;
            let base_radius = r.f32()?.clamp(MIN_TAPER_RADIUS, 20.0);
            let rest_angle = r.f32()?;
            let spacing = r.f32()?.clamp(0.4, 1.5);
            let stiffness = r.f32()?.clamp(0.2, 3.0);
            let muscle_channel = r.u8()? % BRAIN_OUTPUTS as u8;
            let muscle_gain = r.f32()?.clamp(-2.0, 2.0);
            let flex = if version >= 2 {
                r.f32()?.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            let hue_offset = r.f32()?.clamp(-1.0, 1.0);
            let mut seg = Segment {
                parent,
                kind,
                x,
                y,
                vx: svx,
                vy: svy,
                angle,
                omega,
                base_radius,
                radius: base_radius * growth,
                rest_angle,
                spacing,
                stiffness,
                muscle_channel,
                muscle_gain,
                flex,
                hue_offset,
                mass: 1.0,
                inertia: 2.0,
                fx: 0.0,
                fy: 0.0,
                torque: 0.0,
            };
            seg.recompute_mass(growth);
            segs.push(seg);
        }
        let has_radial = genome.segments.iter().skip(1).any(|g| g.radial >= 3);
        let mut c = if radial_repaired {
            let root_angle = segs[0].angle;
            let mut rebuilt = Creature::from_genome(
                id,
                sp,
                generation,
                genome,
                cx,
                cy,
                root_angle,
                growth,
                Some(energy),
                &laws,
            );
            rebuilt.age = age;
            rebuilt.repro_cooldown = repro_cooldown;
            rebuilt.vx = vx;
            rebuilt.vy = vy;
            rebuilt.touch_other = touch_other;
            rebuilt.touch_kin = touch_kin;
            rebuilt.bend_sense = bend_sense;
            rebuilt.last_attacker = last_attacker;
            rebuilt.hidden = hidden;
            rebuilt.senses = senses;
            rebuilt.motor = motor;
            rebuilt
        } else {
            if has_radial {
                let plan = genome.develop(laws.max_segments as usize);
                if plan.len() == segs.len() {
                    for (seg, bp) in segs.iter_mut().zip(plan.iter()) {
                        if (seg.rest_angle - bp.rest_angle).abs() > 1e-4 {
                            seg.rest_angle = bp.rest_angle;
                        }
                        if (seg.muscle_gain - bp.muscle_gain).abs() > 1e-4 {
                            seg.muscle_gain = bp.muscle_gain;
                        }
                        seg.muscle_channel = bp.muscle_channel;
                    }
                }
            }
            Creature {
                id,
                species: sp,
                generation,
                age,
                repro_cooldown,
                growth,
                energy,
                max_energy: 30.0,
                repro_threshold: 24.0,
                total_mass: 1.0,
                cx,
                cy,
                vx,
                vy,
                alive: true,
                has_eye,
                has_shell,
                has_weapon,
                has_tail,
                touch_other,
                touch_kin,
                bend_sense,
                last_attacker,
                genome,
                segs,
                hidden,
                senses,
                motor,
            }
        };
        c.recompute_stats(&laws);
        c.energy = c.energy.min(c.max_energy);
        creatures.push(c);
    }

    if r.pos != payload_len {
        return None;
    }

    let mut world = World {
        seed,
        time,
        laws: laws.clone(),
        rng: Rng::from_state(rng_state),
        fields,
        ecology: Ecology {
            world_seed: seed,
            next_species_id,
            species,
            milestones,
            events: Vec::new(),
        },
        creatures,
        next_creature_id,
        total_births,
        total_deaths,
        total_kills,
        neutral_control,
        scratch: PhysicsScratch::default(),
        exports: ExportBuffers::default(),
    };
    world.refresh_species_stats(time);

    if let Some(patch) = laws_patch
        && !patch.trim().is_empty()
    {
        world.patch_laws_json(patch);
    }
    world.sync_exports();
    Some(world)
}
