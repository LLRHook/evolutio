//! Main Vita simulation world: creatures, metabolism, brain evaluation,
//! reproduction, interaction API, and flat typed-array views for WASM.

use serde::{Deserialize, Serialize};

use crate::fields::Fields;
use crate::genome::{BRAIN_INPUTS, BRAIN_OUTPUTS, Genome, SegmentKind};
use crate::laws::Laws;
use crate::math::{PI, Rng, sanitize_f32, sincos_f32, tanh_f32, wrap_angle};
use crate::physics::{
    PhysicsScratch, resolve_collisions_and_combat, sense_eyes, step_creature_physics,
};
use crate::species::{Ecology, SimEvent, SpeciesInfo, SpeciesTraits};

/// Live physical state of one body segment.
#[derive(Clone, Debug)]
pub struct Segment {
    pub parent: i16,
    pub kind: SegmentKind,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub angle: f32,
    pub omega: f32,
    pub base_radius: f32,
    pub radius: f32,
    pub rest_angle: f32,
    pub spacing: f32,
    pub stiffness: f32,
    pub muscle_channel: u8,
    pub muscle_gain: f32,
    pub flex: f32,
    pub hue_offset: f32,
    pub mass: f32,
    pub inertia: f32,
    pub fx: f32,
    pub fy: f32,
    pub torque: f32,
}

impl Segment {
    pub fn recompute_mass(&mut self, growth: f32) {
        self.radius = (self.base_radius * growth).max(1.8);
        let area = PI * self.radius * self.radius;
        self.mass = (area * self.kind.density() * 0.008).max(0.2);
        self.inertia = (0.5 * self.mass * self.radius * self.radius).max(1.0);
    }
}

/// Live creature state.
#[derive(Clone, Debug)]
pub struct Creature {
    pub id: u32,
    pub species: u32,
    pub generation: u32,
    pub age: u32,
    pub repro_cooldown: u32,
    pub growth: f32,
    pub energy: f32,
    pub max_energy: f32,
    pub repro_threshold: f32,
    pub total_mass: f32,
    pub cx: f32,
    pub cy: f32,
    pub vx: f32,
    pub vy: f32,
    pub alive: bool,
    pub has_eye: bool,
    pub has_shell: bool,
    pub has_weapon: bool,
    pub has_tail: bool,
    pub touch_other: f32,
    pub touch_kin: f32,
    pub bend_sense: f32,
    pub last_attacker: Option<(u32, u32, u64)>, // (killer_id, killer_species, step)
    pub genome: Genome,
    pub segs: Vec<Segment>,
    pub hidden: Vec<f32>,
    pub senses: [f32; BRAIN_INPUTS],
    pub motor: [f32; BRAIN_OUTPUTS],
}

impl Creature {
    #[allow(clippy::too_many_arguments)]
    pub fn from_genome(
        id: u32,
        species: u32,
        generation: u32,
        genome: Genome,
        x: f32,
        y: f32,
        heading: f32,
        growth: f32,
        energy: Option<f32>,
        laws: &Laws,
    ) -> Self {
        let plan = genome.develop(laws.max_segments as usize);
        let mut segs: Vec<Segment> = Vec::with_capacity(plan.len());

        let mut has_eye = false;
        let mut has_shell = false;
        let mut has_weapon = false;
        let mut has_tail = false;

        for (idx, p) in plan.iter().enumerate() {
            match p.kind {
                SegmentKind::Eye => has_eye = true,
                SegmentKind::Shell => has_shell = true,
                SegmentKind::Mouth | SegmentKind::Spike => has_weapon = true,
                SegmentKind::Tail => has_tail = true,
                _ => {}
            }
            let (sx, sy, sang) = if idx == 0 || p.parent < 0 {
                (x, y, wrap_angle(heading))
            } else {
                let pi = (p.parent as usize).min(segs.len() - 1);
                let par = &segs[pi];
                let ang = wrap_angle(par.angle + p.rest_angle);
                let dist = (par.base_radius + p.radius) * growth * p.spacing;
                let (sn, cs) = sincos_f32(ang);
                (
                    (par.x + cs * dist).clamp(6.0, laws.world_width - 6.0),
                    (par.y + sn * dist).clamp(6.0, laws.world_height - 6.0),
                    ang,
                )
            };
            let mut seg = Segment {
                parent: p.parent,
                kind: p.kind,
                x: sx,
                y: sy,
                vx: 0.0,
                vy: 0.0,
                angle: sang,
                omega: 0.0,
                base_radius: p.radius,
                radius: p.radius * growth,
                rest_angle: p.rest_angle,
                spacing: p.spacing,
                stiffness: p.stiffness,
                muscle_channel: p.muscle_channel,
                muscle_gain: p.muscle_gain,
                flex: 0.0,
                hue_offset: p.hue_offset,
                mass: 1.0,
                inertia: 2.0,
                fx: 0.0,
                fy: 0.0,
                torque: 0.0,
            };
            seg.recompute_mass(growth);
            segs.push(seg);
        }

        let hidden_len = genome.brain.hidden as usize;
        let mut c = Self {
            id,
            species,
            generation,
            age: 0,
            repro_cooldown: laws.repro_cooldown / 2,
            growth,
            energy: 0.0,
            max_energy: 30.0,
            repro_threshold: 24.0,
            total_mass: 1.0,
            cx: x,
            cy: y,
            vx: 0.0,
            vy: 0.0,
            alive: true,
            has_eye,
            has_shell,
            has_weapon,
            has_tail,
            touch_other: 0.0,
            touch_kin: 0.0,
            bend_sense: 0.0,
            last_attacker: None,
            genome,
            segs,
            hidden: vec![0.0; hidden_len],
            senses: [0.0; BRAIN_INPUTS],
            motor: [0.0; BRAIN_OUTPUTS],
        };
        c.recompute_stats(laws);
        let mut sum_m = 0.0_f32;
        let mut sum_x = 0.0_f32;
        let mut sum_y = 0.0_f32;
        for s in &c.segs {
            sum_m += s.mass;
            sum_x += s.x * s.mass;
            sum_y += s.y * s.mass;
        }
        if sum_m > 0.0 {
            c.cx = sum_x / sum_m;
            c.cy = sum_y / sum_m;
        }
        c.energy = energy
            .unwrap_or(c.max_energy * 0.72)
            .clamp(1.0, c.max_energy);
        c
    }

    pub fn recompute_stats(&mut self, laws: &Laws) {
        let mut max_e = 0.0_f32;
        let mut base_e = 0.0_f32;
        let mut mass = 0.0_f32;
        for s in &mut self.segs {
            s.recompute_mass(self.growth);
            let area = s.radius * s.radius * 0.032;
            let cap = area * 22.0;
            base_e += cap;
            max_e += if s.kind == SegmentKind::Store {
                cap * laws.store_capacity
            } else {
                cap
            };
            mass += s.mass;
        }
        self.max_energy = max_e.max(8.0);
        let seg_n = self.segs.len().max(1) as f32;
        let repro_allom = (1.0 + 0.055 * (seg_n - 1.0)).min(1.85);
        self.repro_threshold = (base_e * 0.68 * laws.repro_cost_factor / repro_allom)
            .clamp(5.0, self.max_energy * 0.88);
        self.total_mass = mass.max(0.12);
    }

    /// Evaluate the recurrent brain on `self.senses`, updating `self.hidden` and `self.motor`.
    pub fn step_brain(&mut self) {
        let b = &self.genome.brain;
        let h = b.hidden as usize;
        if self.hidden.len() != h {
            self.hidden.resize(h, 0.0);
        }
        let mut next_h = [0.0_f32; crate::genome::MAX_HIDDEN];

        for r in 0..h {
            let mut acc = b.bias[r];
            let in_row = r * BRAIN_INPUTS;
            for c in 0..BRAIN_INPUTS {
                acc += b.w_in[in_row + c] * self.senses[c];
            }
            let rec_row = r * h;
            for c in 0..h {
                acc += b.w_rec[rec_row + c] * self.hidden[c];
            }
            let leak = b.leak[r];
            next_h[r] = self.hidden[r] * (1.0 - leak) + tanh_f32(acc) * leak;
        }
        self.hidden[..h].copy_from_slice(&next_h[..h]);

        for o in 0..BRAIN_OUTPUTS {
            let mut acc = b.out_bias[o];
            let out_row = o * h;
            for c in 0..h {
                acc += b.w_out[out_row + c] * self.hidden[c];
            }
            self.motor[o] = tanh_f32(acc);
        }
    }
}

/// Packed flat views matching `docs/ARCHITECTURE.md` ("vita in the page").
#[derive(Clone, Debug, Default)]
pub struct ExportBuffers {
    /// 10 floats per segment: x, y, radius, angle, kind, hue, energy, creature_index, parent, flex.
    pub segments: Vec<f32>,
    pub c_id: Vec<u32>,
    pub c_species: Vec<u32>,
    pub c_x: Vec<f32>,
    pub c_y: Vec<f32>,
    pub c_vx: Vec<f32>,
    pub c_vy: Vec<f32>,
    pub c_energy: Vec<f32>,
    pub c_age: Vec<u32>,
    pub c_generation: Vec<u32>,
    pub c_first_segment: Vec<u32>,
    pub c_segment_count: Vec<u32>,
}

/// Readable inspection payload returned by `world.inspect(i)`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatureInspection {
    pub index: usize,
    pub id: u32,
    pub species: u32,
    pub species_name: String,
    pub generation: u32,
    pub age: u32,
    pub growth: f32,
    pub energy: f32,
    pub max_energy: f32,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub segment_count: usize,
    pub genome: Genome,
    pub senses: SenseReport,
    pub motor: [f32; BRAIN_OUTPUTS],
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SenseReport {
    pub light: f32,
    pub light_grad_fwd: f32,
    pub light_grad_side: f32,
    pub food: f32,
    pub food_grad_fwd: f32,
    pub food_grad_side: f32,
    pub energy_frac: f32,
    pub touch_other: f32,
    pub touch_kin: f32,
    pub speed_fwd: f32,
    pub eye_prey: f32,
    pub eye_angle: f32,
    pub eye_threat: f32,
    pub waste: f32,
}

/// Summary statistics for observation and tuning.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WorldStats {
    pub step: u64,
    pub population: usize,
    pub total_segments: usize,
    pub living_species: usize,
    pub total_species_ever: u32,
    pub mean_segments: f32,
    pub mean_radius: f32,
    pub mean_speed: f32,
    pub mean_energy: f32,
    pub mean_generation: f32,
    pub frac_ge3_segs: f32,
    pub size_span_ratio: f32,
    pub max_bond_ratio: f32,
    pub leaf_frac: f32,
    pub mouth_frac: f32,
    pub tail_frac: f32,
    pub eye_frac: f32,
    pub spike_frac: f32,
    pub shell_frac: f32,
    pub store_frac: f32,
    pub total_births: u64,
    pub total_deaths: u64,
    pub total_kills: u64,
}

/// The complete living simulation world.
#[derive(Clone, Debug)]
pub struct World {
    pub seed: u64,
    pub time: u64,
    pub laws: Laws,
    pub rng: Rng,
    pub fields: Fields,
    pub ecology: Ecology,
    pub creatures: Vec<Creature>,
    pub next_creature_id: u32,
    pub total_births: u64,
    pub total_deaths: u64,
    pub total_kills: u64,
    pub neutral_control: bool,
    pub scratch: PhysicsScratch,
    pub exports: ExportBuffers,
}

impl World {
    /// Create a new world seeded with the single founding cell at the bright optical centre.
    pub fn new(seed: u64, mut laws: Laws) -> Self {
        laws.clamp();
        let rng = Rng::new(seed);
        let fields = Fields::new(&laws);
        let founder_genome = Genome::first_cell();
        let ecology = Ecology::new(seed, &founder_genome, &laws);
        let founder = Creature::from_genome(
            1,
            1,
            0,
            founder_genome,
            laws.world_width * 0.5,
            laws.world_height * 0.5,
            0.0,
            1.0,
            None,
            &laws,
        );
        let mut world = Self {
            seed,
            time: 0,
            laws,
            rng,
            fields,
            ecology,
            creatures: vec![founder],
            next_creature_id: 2,
            total_births: 0,
            total_deaths: 0,
            total_kills: 0,
            neutral_control: false,
            scratch: PhysicsScratch::default(),
            exports: ExportBuffers::default(),
        };
        world.sync_exports();
        world
    }

    pub fn set_neutral_control(&mut self, enabled: bool) {
        self.neutral_control = enabled;
    }

    /// Patch laws live while keeping the world running cleanly.
    pub fn patch_laws_json(&mut self, json: &str) {
        let before = self.laws.clone();
        self.laws.patch_json(json);
        if self.laws == before {
            return;
        }
        let dims_changed = (before.world_width - self.laws.world_width).abs() > 1e-3
            || (before.world_height - self.laws.world_height).abs() > 1e-3;
        if dims_changed {
            self.fields.update_dimensions(&self.laws);
            for c in &mut self.creatures {
                for s in &mut c.segs {
                    s.x = s.x.clamp(4.0, self.laws.world_width - 4.0);
                    s.y = s.y.clamp(4.0, self.laws.world_height - 4.0);
                }
            }
        }
        if dims_changed
            || (before.light_intensity - self.laws.light_intensity).abs() > 1e-6
            || (before.light_contrast - self.laws.light_contrast).abs() > 1e-6
        {
            self.fields.recompute_light(&self.laws);
        }
        for c in &mut self.creatures {
            c.recompute_stats(&self.laws);
            c.energy = c.energy.min(c.max_energy);
        }
    }

    /// Advance the simulation by `n` steps and refresh flat export views.
    pub fn step(&mut self, n: u32) {
        let count = n.min(250_000);
        for _ in 0..count {
            self.step_one();
        }
        self.sync_exports();
    }

    fn step_one(&mut self) {
        self.time = self.time.saturating_add(1);
        let step = self.time;

        // 1. Update fields & self-shading
        self.fields.step(&self.laws, step);
        self.fields.clear_shade();
        for c in &self.creatures {
            if !c.alive {
                continue;
            }
            for s in &c.segs {
                match s.kind {
                    SegmentKind::Leaf => {
                        self.fields.add_shade(s.x, s.y, s.radius * s.radius * 0.85);
                    }
                    SegmentKind::Body => {
                        self.fields.add_shade(s.x, s.y, s.radius * s.radius * 0.45);
                    }
                    _ => {}
                }
            }
        }

        // 2. Build eye spatial grid only if any creature actually has eyes
        let any_eye = self.creatures.iter().any(|c| c.alive && c.has_eye);
        if any_eye {
            self.scratch.build_eye_grid(&self.creatures, &self.laws);
        }

        // 3. Sense environment + eyes, run recurrent brain
        for ci in 0..self.creatures.len() {
            if !self.creatures[ci].alive {
                continue;
            }
            let (eye_prey, eye_angle, eye_threat) = if any_eye && self.creatures[ci].has_eye {
                sense_eyes(ci, &self.creatures, &self.scratch, &self.laws)
            } else {
                (0.0, 0.0, 0.0)
            };
            let c = &mut self.creatures[ci];
            let root = &c.segs[0];
            let (sin_h, cos_h) = sincos_f32(root.angle);

            let (light_v, lgx, lgy) =
                self.fields
                    .sample_with_grad(&self.fields.light, root.x, root.y);
            let (food_v, fgx, fgy) =
                self.fields
                    .sample_with_grad(&self.fields.nutrient, root.x, root.y);
            let waste_v = self.fields.waste[self.fields.cell_index(root.x, root.y)];

            let lg_fwd = (lgx * cos_h + lgy * sin_h) * 45.0;
            let lg_side = (-lgx * sin_h + lgy * cos_h) * 45.0;
            let fg_fwd = (fgx * cos_h + fgy * sin_h) * 45.0;
            let fg_side = (-fgx * sin_h + fgy * cos_h) * 45.0;
            let proprio = c.bend_sense * 1.8;
            let e_frac = (c.energy / c.max_energy.max(1.0)) * 2.0 - 1.0;

            c.senses = [
                1.0,
                tanh_f32(light_v * 1.1),
                tanh_f32(lg_fwd),
                tanh_f32(lg_side),
                tanh_f32(food_v * 1.4),
                tanh_f32(fg_fwd),
                tanh_f32(fg_side),
                e_frac.clamp(-1.0, 1.0),
                c.touch_other - c.touch_kin * 0.5,
                tanh_f32(proprio),
                eye_prey.clamp(0.0, 1.0),
                eye_angle.clamp(-1.0, 1.0),
                eye_threat.clamp(0.0, 1.0),
                tanh_f32(waste_v * 1.5),
            ];
            c.step_brain();
        }

        // 4. Soft-body physics + anisotropic drag
        self.scratch.muscle_works.clear();
        self.scratch.muscle_works.resize(self.creatures.len(), 0.0);
        for (ci, c) in self.creatures.iter_mut().enumerate() {
            if !c.alive {
                continue;
            }
            let (mw, tail_eff) = step_creature_physics(c, &self.fields, &self.laws, &mut self.rng);
            self.scratch.muscle_works[ci] = mw;
            if c.has_tail
                && self.ecology.milestones.first_used_tail.is_none()
                && tail_eff > 0.25
                && (c.vx * c.vx + c.vy * c.vy) > 0.22
            {
                self.ecology.milestones.first_used_tail = Some(step);
                self.ecology.push_event(SimEvent::Milestone {
                    step,
                    kind: "first_used_tail",
                    creature_id: c.id,
                    species: c.species,
                });
            }
        }

        // 5. Spatial collisions, touch, mouth predation, spike damage
        self.scratch.build_segment_grid(&self.creatures, &self.laws);
        resolve_collisions_and_combat(
            &mut self.creatures,
            &self.scratch,
            &mut self.fields,
            &self.laws,
            step,
            self.neutral_control,
        );
        // Re-enforce bond constraints after collision impulses so fights never stretch bodies.
        for c in &mut self.creatures {
            if c.alive && c.segs.len() > 1 {
                crate::physics::enforce_bond_constraints(c, &self.laws);
            }
        }

        // 6. Metabolism, growth, reproduction, death
        let mut newborns: Vec<Creature> = Vec::new();
        let current_pop = self.creatures.len();
        let max_pop = self.laws.max_creatures as usize;

        for ci in 0..self.creatures.len() {
            let c = &mut self.creatures[ci];
            if !c.alive {
                continue;
            }
            c.age = c.age.saturating_add(1);
            c.repro_cooldown = c.repro_cooldown.saturating_sub(1);

            if self.neutral_control {
                // Neutral control: uniform energy income/upkeep independent of traits,
                // reproduction independent of energy, random turnover matched to ~50 generations.
                if c.growth < 1.0 {
                    c.growth = (c.growth + self.laws.growth_rate).min(1.0);
                    c.recompute_stats(&self.laws);
                }
                c.energy = c.max_energy * 0.7;
                let death_p = if current_pop > 340 {
                    0.0010
                } else if current_pop > 220 {
                    0.00045
                } else {
                    0.00015
                };
                if c.age > self.laws.max_age || (current_pop > 10 && self.rng.chance(death_p)) {
                    c.energy = 0.0;
                    c.alive = false;
                } else if c.growth >= 0.94
                    && c.repro_cooldown == 0
                    && current_pop + newborns.len() < 380.min(max_pop)
                    && self.rng.chance(0.0014)
                {
                    c.repro_cooldown = self.laws.repro_cooldown;
                    let child = self.spawn_offspring(ci, step);
                    newborns.push(child);
                }
                continue;
            }

            let temp = self.laws.temperature;
            let mut income = 0.0_f32;
            let mut upkeep = 0.0_f32;

            for s in &c.segs {
                let area = s.radius * s.radius * 0.032;
                let cell = self.fields.cell_index(s.x, s.y);
                match s.kind {
                    SegmentKind::Leaf => {
                        let light = self.fields.effective_light(s.x, s.y, &self.laws);
                        let nut = self.fields.nutrient[cell];
                        let boost = 0.55 + 0.90 * (nut / (0.35 + nut));
                        let gain = area * self.laws.leaf_rate * light * boost * temp;
                        self.fields.consume_nutrient(
                            s.x,
                            s.y,
                            gain * self.laws.leaf_nutrient_uptake * 0.12,
                        );
                        income += gain;
                    }
                    SegmentKind::Body => {
                        let light = self.fields.effective_light(s.x, s.y, &self.laws);
                        let nut = self.fields.nutrient[cell];
                        let boost = 0.65 + 0.60 * (nut / (0.35 + nut));
                        let gain = area
                            * self.laws.leaf_rate
                            * self.laws.body_leaf_factor
                            * light
                            * boost
                            * temp;
                        income += gain;
                    }
                    SegmentKind::Mouth => {
                        // 1 unit of nutrient holds 5.0 energy; 72% assimilation obeys 2nd law.
                        // Intake scales linearly with mouth gape width rather than area so giant
                        // balloon-mouths cannot out-scale their metabolic cost.
                        let gape = s.radius * 0.192;
                        let want = gape * self.laws.mouth_detritus_rate * 0.09 * temp;
                        let taken = self.fields.consume_nutrient(s.x, s.y, want);
                        income += taken * 3.6;
                    }
                    _ => {}
                }
                let mut seg_upkeep = area * self.laws.base_upkeep * s.kind.upkeep_factor();
                match s.kind {
                    // Superlinear jaw/digestive cost keeps mouths proportional to bodies.
                    SegmentKind::Mouth => {
                        seg_upkeep *= 1.0 + 0.12 * s.radius;
                    }
                    // Retinal & optic-nerve processing overhead keeps eyes from clustering densely.
                    SegmentKind::Eye => {
                        seg_upkeep += 0.0024;
                    }
                    _ => {}
                }
                upkeep += seg_upkeep;
            }

            // Gentle Kleiber allometry normalized at founding cell area (1.57),
            // computed via exact IEEE-754 sqrt(sqrt(.)) for cross-platform bit determinism:
            // tiny bodies burn slightly hotter (fast r-strategists) while large bodies are
            // metabolically frugal (slow K-strategists), letting both coexist at 5:1+ size spans.
            let mut total_area = 0.0_f32;
            for s in &c.segs {
                total_area += s.radius * s.radius * 0.032;
            }
            let q = (1.57 / total_area.max(0.38)).sqrt().sqrt();
            let allometry = (0.70 * q + 0.30).clamp(0.62, 1.28);
            upkeep = upkeep * allometry + 0.0012;

            upkeep += (c.genome.brain.hidden as f32) * self.laws.brain_cost;
            upkeep += self.scratch.muscle_works[ci] * self.laws.muscle_cost;

            let root_cell = self.fields.cell_index(c.segs[0].x, c.segs[0].y);
            let local_waste = self.fields.waste[root_cell];
            upkeep *= 1.0 + local_waste * self.laws.waste_toxicity;

            // Allometric lifespan: larger organisms live longer to balance slower growth/reproduction.
            let life_scale = (0.75 + 0.22 * total_area.sqrt()).clamp(0.75, 1.75);
            let eff_max_age = ((self.laws.max_age as f32) * life_scale) as u32;
            if c.age > eff_max_age {
                let over = (c.age - eff_max_age) as f32;
                let mult = 1.0 + over / (eff_max_age as f32 * 0.35).max(100.0);
                upkeep *= mult;
            }
            upkeep *= temp;

            c.energy = (c.energy + income - upkeep).min(c.max_energy);
            self.fields
                .add_waste(c.segs[0].x, c.segs[0].y, upkeep * 0.008);

            // Juvenile growth
            if c.growth < 1.0 && c.energy > c.max_energy * 0.25 {
                let dg = self.laws.growth_rate.min(1.0 - c.growth);
                c.growth += dg;
                c.energy -= dg * c.max_energy * 0.22;
                c.recompute_stats(&self.laws);
            }

            // Death check
            if c.energy <= 0.0 {
                c.alive = false;
                continue;
            }

            // Reproduction check
            if c.growth >= 0.94
                && c.repro_cooldown == 0
                && c.energy >= c.repro_threshold
                && current_pop + newborns.len() < max_pop
            {
                let child_e = c.energy * c.genome.child_share;
                let overhead = c.energy * 0.06;
                c.energy = (c.energy - child_e - overhead).max(1.0);
                c.repro_cooldown = self.laws.repro_cooldown;
                self.fields.deposit_nutrient(c.cx, c.cy, overhead * 0.05);
                let mut child = self.spawn_offspring(ci, step);
                child.energy = child_e.clamp(1.0, child.max_energy);
                newborns.push(child);
            }
        }

        // Process deaths (corpse return, kill events, death events)
        let mut i = 0;
        while i < self.creatures.len() {
            if self.creatures[i].alive {
                i += 1;
                continue;
            }
            let dead = self.creatures.remove(i);
            self.total_deaths += 1;

            if !self.neutral_control {
                // Consistent 5.0 energy per nutrient unit (strictly dissipative cycle)
                let biomass_e = dead.max_energy * 0.28 + dead.energy.max(0.0);
                let per_seg =
                    (biomass_e * self.laws.corpse_return * 0.20) / (dead.segs.len().max(1) as f32);
                for s in &dead.segs {
                    self.fields.deposit_nutrient(s.x, s.y, per_seg);
                }
            }

            let killed_by = dead
                .last_attacker
                .filter(|&(_, _, atk_step)| step.saturating_sub(atk_step) <= 80);
            let cause = if let Some((killer_id, killer_sp, _)) = killed_by {
                self.total_kills += 1;
                self.ecology.push_event(SimEvent::Kill {
                    step,
                    killer_id,
                    victim_id: dead.id,
                    killer_species: killer_sp,
                    victim_species: dead.species,
                    x: dead.cx,
                    y: dead.cy,
                });
                if self.ecology.milestones.first_predator.is_none() {
                    self.ecology.milestones.first_predator = Some(step);
                    self.ecology.push_event(SimEvent::Milestone {
                        step,
                        kind: "first_predator",
                        creature_id: killer_id,
                        species: killer_sp,
                    });
                }
                "killed"
            } else if dead.age > self.laws.max_age {
                "age"
            } else {
                "starved"
            };

            self.ecology.push_event(SimEvent::Death {
                step,
                creature_id: dead.id,
                species: dead.species,
                cause,
                x: dead.cx,
                y: dead.cy,
            });
        }

        // Append newborns
        self.creatures.extend(newborns);

        // Update species populations and trait aggregates periodically (every 10 steps or on birth/death)
        if step.is_multiple_of(10) || self.creatures.len() <= 8 {
            self.refresh_species_stats(step);
        }
    }

    fn spawn_offspring(&mut self, parent_idx: usize, step: u64) -> Creature {
        let (p_id, p_sp, p_gen, p_x, p_y, p_ang, p_r, p_genome) = {
            let p = &self.creatures[parent_idx];
            (
                p.id,
                p.species,
                p.generation,
                p.segs[0].x,
                p.segs[0].y,
                p.segs[0].angle,
                p.segs[0].radius,
                p.genome.clone(),
            )
        };

        let child_genome = p_genome.mutate(&mut self.rng, &self.laws);
        let spread_ang = wrap_angle(p_ang + PI + self.rng.signed_f32() * 1.1);
        let (sn, cs) = sincos_f32(spread_ang);
        let dist = p_r * 2.1 + 4.0;
        let cx = (p_x + cs * dist).clamp(10.0, self.laws.world_width - 10.0);
        let cy = (p_y + sn * dist).clamp(10.0, self.laws.world_height - 10.0);
        let child_heading = wrap_angle(p_ang + self.rng.signed_f32() * 0.9);

        let child_sp =
            self.ecology
                .classify_offspring(p_sp, &child_genome, step, cx, cy, &self.laws);
        let child_id = self.next_creature_id;
        self.next_creature_id = self.next_creature_id.saturating_add(1);
        self.total_births += 1;

        let mut child = Creature::from_genome(
            child_id,
            child_sp,
            p_gen.saturating_add(1),
            child_genome,
            cx,
            cy,
            child_heading,
            0.60,
            None,
            &self.laws,
        );
        // Gentle separation impulse so parent and newborn part cleanly
        for s in &mut child.segs {
            s.vx = cs * 0.35;
            s.vy = sn * 0.35;
        }

        // Record milestones
        if self.ecology.milestones.first_division.is_none() {
            self.ecology.milestones.first_division = Some(step);
            self.ecology.push_event(SimEvent::Milestone {
                step,
                kind: "first_division",
                creature_id: child_id,
                species: child_sp,
            });
        }
        for s in &child.segs {
            match s.kind {
                SegmentKind::Leaf if self.ecology.milestones.first_leaf.is_none() => {
                    self.ecology.milestones.first_leaf = Some(step);
                    self.ecology.push_event(SimEvent::Milestone {
                        step,
                        kind: "first_leaf",
                        creature_id: child_id,
                        species: child_sp,
                    });
                }
                SegmentKind::Mouth if self.ecology.milestones.first_mouth.is_none() => {
                    self.ecology.milestones.first_mouth = Some(step);
                    self.ecology.push_event(SimEvent::Milestone {
                        step,
                        kind: "first_mouth",
                        creature_id: child_id,
                        species: child_sp,
                    });
                }
                SegmentKind::Tail if self.ecology.milestones.first_tail.is_none() => {
                    self.ecology.milestones.first_tail = Some(step);
                    self.ecology.push_event(SimEvent::Milestone {
                        step,
                        kind: "first_tail",
                        creature_id: child_id,
                        species: child_sp,
                    });
                }
                SegmentKind::Eye if self.ecology.milestones.first_eye.is_none() => {
                    self.ecology.milestones.first_eye = Some(step);
                    self.ecology.push_event(SimEvent::Milestone {
                        step,
                        kind: "first_eye",
                        creature_id: child_id,
                        species: child_sp,
                    });
                }
                SegmentKind::Spike if self.ecology.milestones.first_spike.is_none() => {
                    self.ecology.milestones.first_spike = Some(step);
                    self.ecology.push_event(SimEvent::Milestone {
                        step,
                        kind: "first_spike",
                        creature_id: child_id,
                        species: child_sp,
                    });
                }
                SegmentKind::Shell if self.ecology.milestones.first_shell.is_none() => {
                    self.ecology.milestones.first_shell = Some(step);
                    self.ecology.push_event(SimEvent::Milestone {
                        step,
                        kind: "first_shell",
                        creature_id: child_id,
                        species: child_sp,
                    });
                }
                SegmentKind::Store if self.ecology.milestones.first_store.is_none() => {
                    self.ecology.milestones.first_store = Some(step);
                    self.ecology.push_event(SimEvent::Milestone {
                        step,
                        kind: "first_store",
                        creature_id: child_id,
                        species: child_sp,
                    });
                }
                _ => {}
            }
        }

        self.ecology.push_event(SimEvent::Birth {
            step,
            creature_id: child_id,
            parent_id: p_id,
            species: child_sp,
            x: cx,
            y: cy,
        });
        child
    }

    pub fn refresh_species_stats(&mut self, step: u64) {
        let mut prev_pop: Vec<(u32, u32)> = self
            .ecology
            .species
            .iter()
            .map(|s| (s.id, s.population))
            .collect();
        for sp in &mut self.ecology.species {
            sp.population = 0;
            sp.traits = SpeciesTraits::default();
        }
        for c in &self.creatures {
            if !c.alive {
                continue;
            }
            if let Some(sp) = self.ecology.species.iter_mut().find(|s| s.id == c.species) {
                sp.population += 1;
                sp.traits.segments += c.segs.len() as f32;
                sp.traits.hue += c.genome.hue;
                sp.traits.speed += (c.vx * c.vx + c.vy * c.vy).sqrt();
                let mut r_sum = 0.0_f32;
                for s in &c.segs {
                    r_sum += s.base_radius;
                    match s.kind {
                        SegmentKind::Body => {}
                        SegmentKind::Leaf => sp.traits.leaf += 1.0,
                        SegmentKind::Mouth => sp.traits.mouth += 1.0,
                        SegmentKind::Spike => sp.traits.spike += 1.0,
                        SegmentKind::Tail => sp.traits.tail += 1.0,
                        SegmentKind::Eye => sp.traits.eye += 1.0,
                        SegmentKind::Shell => sp.traits.shell += 1.0,
                        SegmentKind::Store => sp.traits.store += 1.0,
                    }
                }
                sp.traits.radius += r_sum / (c.segs.len().max(1) as f32);
            }
        }
        let mut extinct_events = Vec::new();
        for (idx, sp) in self.ecology.species.iter_mut().enumerate() {
            if sp.population > 0 {
                sp.peak_population = sp.peak_population.max(sp.population);
                sp.extinct_at = None;
                let inv = 1.0 / sp.population as f32;
                sp.traits.segments *= inv;
                sp.traits.radius *= inv;
                sp.traits.leaf *= inv;
                sp.traits.mouth *= inv;
                sp.traits.tail *= inv;
                sp.traits.eye *= inv;
                sp.traits.spike *= inv;
                sp.traits.shell *= inv;
                sp.traits.store *= inv;
                sp.traits.hue *= inv;
                sp.traits.speed *= inv;
            } else if prev_pop[idx].1 > 0 {
                sp.extinct_at = Some(step);
                extinct_events.push((sp.id, sp.name.clone()));
            }
        }
        prev_pop.clear();
        for (id, name) in extinct_events {
            self.ecology.push_event(SimEvent::Extinct {
                step,
                species: id,
                name,
            });
        }
    }

    /// Pack flat typed arrays for zero-copy JS views.
    pub fn sync_exports(&mut self) {
        let nc = self.creatures.len();
        let ex = &mut self.exports;
        ex.segments.clear();
        ex.c_id.clear();
        ex.c_species.clear();
        ex.c_x.clear();
        ex.c_y.clear();
        ex.c_vx.clear();
        ex.c_vy.clear();
        ex.c_energy.clear();
        ex.c_age.clear();
        ex.c_generation.clear();
        ex.c_first_segment.clear();
        ex.c_segment_count.clear();

        ex.c_id.reserve(nc);
        ex.c_species.reserve(nc);
        ex.c_x.reserve(nc);
        ex.c_y.reserve(nc);
        ex.c_vx.reserve(nc);
        ex.c_vy.reserve(nc);
        ex.c_energy.reserve(nc);
        ex.c_age.reserve(nc);
        ex.c_generation.reserve(nc);
        ex.c_first_segment.reserve(nc);
        ex.c_segment_count.reserve(nc);

        let mut seg_cursor = 0_u32;
        for (ci, c) in self.creatures.iter().enumerate() {
            ex.c_id.push(c.id);
            ex.c_species.push(c.species);
            ex.c_x.push(c.cx);
            ex.c_y.push(c.cy);
            ex.c_vx.push(c.vx);
            ex.c_vy.push(c.vy);
            ex.c_energy.push(c.energy);
            ex.c_age.push(c.age);
            ex.c_generation.push(c.generation);
            ex.c_first_segment.push(seg_cursor);
            ex.c_segment_count.push(c.segs.len() as u32);

            let e_frac = (c.energy / c.max_energy.max(1.0)).clamp(0.0, 1.0);
            let first_seg = seg_cursor;
            for s in &c.segs {
                let hue = (c.genome.hue + s.hue_offset).rem_euclid(1.0);
                let parent_global = if s.parent < 0 {
                    -1.0_f32
                } else {
                    (first_seg + s.parent as u32) as f32
                };
                ex.segments.push(s.x);
                ex.segments.push(s.y);
                ex.segments.push(s.radius);
                ex.segments.push(s.angle);
                ex.segments.push(s.kind as u8 as f32);
                ex.segments.push(hue);
                ex.segments.push(e_frac);
                ex.segments.push(ci as f32);
                ex.segments.push(parent_global);
                ex.segments.push(s.flex.clamp(-1.0, 1.0));
                seg_cursor += 1;
            }
        }
    }

    // --- Interactive player / JS API ---

    pub fn spawn_json(&mut self, genome_json: &str, x: f32, y: f32) -> i32 {
        if self.creatures.len() >= self.laws.max_creatures as usize {
            return -1;
        }
        let genome = if genome_json.trim().is_empty() {
            Genome::first_cell()
        } else {
            match Genome::from_json_lenient(genome_json, self.laws.max_segments as usize) {
                Some(g) => g,
                None => return -1,
            }
        };
        let sx = sanitize_f32(
            x,
            self.laws.world_width * 0.5,
            10.0,
            self.laws.world_width - 10.0,
        );
        let sy = sanitize_f32(
            y,
            self.laws.world_height * 0.5,
            10.0,
            self.laws.world_height - 10.0,
        );
        let sp = self
            .ecology
            .classify_offspring(1, &genome, self.time, sx, sy, &self.laws);
        let id = self.next_creature_id;
        self.next_creature_id = self.next_creature_id.saturating_add(1);
        let heading = self.rng.range_f32(-PI, PI);
        let c = Creature::from_genome(id, sp, 0, genome, sx, sy, heading, 1.0, None, &self.laws);
        self.creatures.push(c);
        self.refresh_species_stats(self.time);
        self.sync_exports();
        (self.creatures.len() - 1) as i32
    }

    pub fn kill(&mut self, index: usize) -> bool {
        if index >= self.creatures.len() {
            return false;
        }
        let dead = self.creatures.remove(index);
        self.total_deaths += 1;
        let biomass_e = dead.max_energy * 0.36 + dead.energy.max(0.0);
        let per_seg =
            (biomass_e * self.laws.corpse_return * 0.055) / (dead.segs.len().max(1) as f32);
        for s in &dead.segs {
            self.fields.deposit_nutrient(s.x, s.y, per_seg);
        }
        self.ecology.push_event(SimEvent::Death {
            step: self.time,
            creature_id: dead.id,
            species: dead.species,
            cause: "culled",
            x: dead.cx,
            y: dead.cy,
        });
        self.refresh_species_stats(self.time);
        self.sync_exports();
        true
    }

    pub fn push(&mut self, index: usize, fx: f32, fy: f32) -> bool {
        if index >= self.creatures.len() || !fx.is_finite() || !fy.is_finite() {
            return false;
        }
        let ix = sanitize_f32(fx, 0.0, -25.0, 25.0);
        let iy = sanitize_f32(fy, 0.0, -25.0, 25.0);
        let c = &mut self.creatures[index];
        for s in &mut c.segs {
            s.vx = (s.vx + ix / s.mass.max(0.4)).clamp(-16.0, 16.0);
            s.vy = (s.vy + iy / s.mass.max(0.4)).clamp(-16.0, 16.0);
        }
        true
    }

    pub fn feed(&mut self, x: f32, y: f32, amount: f32) {
        self.fields.deposit_nutrient(x, y, amount);
    }

    pub fn stir(&mut self, x: f32, y: f32, dx: f32, dy: f32) {
        self.fields.stir(x, y, dx, dy);
    }

    pub fn pick(&self, x: f32, y: f32) -> i32 {
        if !x.is_finite() || !y.is_finite() {
            return -1;
        }
        let mut best_i = -1_i32;
        let mut best_d2 = f32::MAX;
        for (ci, c) in self.creatures.iter().enumerate() {
            for s in &c.segs {
                let dx = s.x - x;
                let dy = s.y - y;
                let d2 = dx * dx + dy * dy;
                let hit_r = s.radius + 6.0;
                if d2 <= hit_r * hit_r && d2 < best_d2 {
                    best_d2 = d2;
                    best_i = ci as i32;
                }
            }
        }
        best_i
    }

    pub fn inspect(&self, index: usize) -> Option<CreatureInspection> {
        let c = self.creatures.get(index)?;
        Some(CreatureInspection {
            index,
            id: c.id,
            species: c.species,
            species_name: self.ecology.species_name(c.species).to_string(),
            generation: c.generation,
            age: c.age,
            growth: c.growth,
            energy: c.energy,
            max_energy: c.max_energy,
            x: c.cx,
            y: c.cy,
            vx: c.vx,
            vy: c.vy,
            segment_count: c.segs.len(),
            genome: c.genome.clone(),
            senses: SenseReport {
                light: c.senses[1],
                light_grad_fwd: c.senses[2],
                light_grad_side: c.senses[3],
                food: c.senses[4],
                food_grad_fwd: c.senses[5],
                food_grad_side: c.senses[6],
                energy_frac: c.senses[7],
                touch_other: c.touch_other,
                touch_kin: c.touch_kin,
                speed_fwd: c.senses[9],
                eye_prey: c.senses[10],
                eye_angle: c.senses[11],
                eye_threat: c.senses[12],
                waste: c.senses[13],
            },
            motor: c.motor,
        })
    }

    pub fn species(&self) -> Vec<SpeciesInfo> {
        self.ecology.public_species()
    }

    pub fn drain_events(&mut self) -> Vec<SimEvent> {
        self.ecology.drain_events()
    }

    /// Compute aggregate population and trait statistics.
    pub fn stats(&self) -> WorldStats {
        let pop = self.creatures.len();
        let mut st = WorldStats {
            step: self.time,
            population: pop,
            living_species: self.ecology.living_species_count(),
            total_species_ever: self.ecology.next_species_id.saturating_sub(1),
            total_births: self.total_births,
            total_deaths: self.total_deaths,
            total_kills: self.total_kills,
            ..WorldStats::default()
        };
        if pop == 0 {
            return st;
        }
        let mut total_seg = 0_usize;
        let mut ge3_count = 0_usize;
        let mut counts = [0_usize; SegmentKind::COUNT];
        let mut sum_r = 0.0_f32;
        let mut sum_spd = 0.0_f32;
        let mut sum_e = 0.0_f32;
        let mut sum_gen = 0.0_f32;
        let mut min_span = f32::MAX;
        let mut max_span = 0.0_f32;
        let mut max_bond = 0.0_f32;

        for c in &self.creatures {
            total_seg += c.segs.len();
            if c.segs.len() >= 3 {
                ge3_count += 1;
            }
            sum_spd += (c.vx * c.vx + c.vy * c.vy).sqrt();
            sum_e += c.energy;
            sum_gen += c.generation as f32;

            let mut x0 = f32::MAX;
            let mut x1 = f32::MIN;
            let mut y0 = f32::MAX;
            let mut y1 = f32::MIN;
            for (si, s) in c.segs.iter().enumerate() {
                counts[s.kind as usize] += 1;
                sum_r += s.base_radius;
                x0 = x0.min(s.x - s.radius);
                x1 = x1.max(s.x + s.radius);
                y0 = y0.min(s.y - s.radius);
                y1 = y1.max(s.y + s.radius);
                if si > 0 && s.parent >= 0 {
                    let p = &c.segs[s.parent as usize];
                    let dx = s.x - p.x;
                    let dy = s.y - p.y;
                    let ratio = (dx * dx + dy * dy).sqrt() / (p.radius + s.radius).max(0.1);
                    if ratio > max_bond {
                        max_bond = ratio;
                    }
                }
            }
            let span = (x1 - x0).max(y1 - y0).max(1.0);
            if c.growth >= 0.85 {
                min_span = min_span.min(span);
                max_span = max_span.max(span);
            }
        }
        let fpop = pop as f32;
        let fseg = total_seg.max(1) as f32;
        st.total_segments = total_seg;
        st.mean_segments = total_seg as f32 / fpop;
        st.mean_radius = sum_r / fseg;
        st.mean_speed = sum_spd / fpop;
        st.mean_energy = sum_e / fpop;
        st.mean_generation = sum_gen / fpop;
        st.frac_ge3_segs = ge3_count as f32 / fpop;
        st.size_span_ratio = if min_span < f32::MAX && min_span > 0.0 {
            max_span / min_span
        } else {
            1.0
        };
        st.max_bond_ratio = max_bond;
        st.leaf_frac = counts[SegmentKind::Leaf as usize] as f32 / fseg;
        st.mouth_frac = counts[SegmentKind::Mouth as usize] as f32 / fseg;
        st.tail_frac = counts[SegmentKind::Tail as usize] as f32 / fseg;
        st.eye_frac = counts[SegmentKind::Eye as usize] as f32 / fseg;
        st.spike_frac = counts[SegmentKind::Spike as usize] as f32 / fseg;
        st.shell_frac = counts[SegmentKind::Shell as usize] as f32 / fseg;
        st.store_frac = counts[SegmentKind::Store as usize] as f32 / fseg;
        st
    }

    /// Deterministic 64-bit state digest for cross-platform (native vs wasm) bit-exactness checks.
    pub fn state_hash(&self) -> u64 {
        let mut h = 0xCBF2_9CE4_8422_2325_u64;
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x0000_0100_0000_01B3);
        };
        mix(self.time);
        for w in self.rng.state() {
            mix(w);
        }
        mix(self.creatures.len() as u64);
        for &f in &self.exports.segments {
            mix(f.to_bits() as u64);
        }
        for &f in &self.fields.nutrient {
            mix(f.to_bits() as u64);
        }
        for &f in &self.fields.waste {
            mix(f.to_bits() as u64);
        }
        h
    }
}
