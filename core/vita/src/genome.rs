//! Body and brain genomes, developmental expansion (bilateral mirror, radial symmetry,
//! serial repetition with taper), mutation, and genetic distance.

use serde::{Deserialize, Serialize};

use crate::laws::Laws;
use crate::math::{PI, Rng, TAU, sanitize_f32, wrap_angle};

pub const BRAIN_INPUTS: usize = 14;
pub const BRAIN_OUTPUTS: usize = 4;
pub const MAX_HIDDEN: usize = 10;
pub const MIN_HIDDEN: usize = 2;

/// Repeated segments can taper below the smallest root segment.
pub(crate) const MIN_TAPER_RADIUS: f32 = 1.6;

/// The eight heritable segment kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum SegmentKind {
    Body = 0,
    Leaf = 1,
    Mouth = 2,
    Spike = 3,
    Tail = 4,
    Eye = 5,
    Shell = 6,
    Store = 7,
}

impl SegmentKind {
    pub const COUNT: usize = 8;

    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Body,
            1 => Self::Leaf,
            2 => Self::Mouth,
            3 => Self::Spike,
            4 => Self::Tail,
            5 => Self::Eye,
            6 => Self::Shell,
            7 => Self::Store,
            _ => Self::Body,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Body => "body",
            Self::Leaf => "leaf",
            Self::Mouth => "mouth",
            Self::Spike => "spike",
            Self::Tail => "tail",
            Self::Eye => "eye",
            Self::Shell => "shell",
            Self::Store => "store",
        }
    }

    pub fn random(rng: &mut Rng) -> Self {
        Self::from_u8((rng.next_u32() % Self::COUNT as u32) as u8)
    }

    /// Relative metabolic upkeep multiplier for this segment type.
    pub fn upkeep_factor(self) -> f32 {
        match self {
            Self::Body => 0.85,
            Self::Leaf => 0.98,
            Self::Mouth => 1.38,
            Self::Spike => 0.55,
            Self::Tail => 0.20,
            Self::Eye => 1.18,
            Self::Shell => 0.78,
            Self::Store => 0.30,
        }
    }

    /// Relative mass density for physics inertia.
    pub fn density(self) -> f32 {
        match self {
            Self::Body => 1.0,
            Self::Leaf => 0.82,
            Self::Mouth => 1.05,
            Self::Spike => 1.15,
            Self::Tail => 0.62,
            Self::Eye => 0.75,
            Self::Shell => 1.60,
            Self::Store => 1.10,
        }
    }
}

/// Allowed radial arm counts (never 4, to prevent four-armed chiral cross silhouettes).
pub const RADIAL_COUNTS: [u8; 5] = [3, 5, 6, 7, 8];

/// Clamp a radial symmetry count to `{1, 3, 5, 6, 7, 8}` (4 maps to 5).
pub fn sanitize_radial(v: u8) -> u8 {
    match v {
        0..=2 => 1,
        4 => 5,
        3 | 5 | 6 | 7 | 8 => v,
        _ => 8,
    }
}

fn default_one_u8() -> u8 {
    1
}
fn default_scale() -> f32 {
    0.85
}

/// One gene in the body blueprint.
///
/// Supports bilateral symmetry (`mirror`), radial symmetry (`radial >= 3`),
/// serial repetition with taper (`repeat > 1`, `scale`, `bend`), and
/// attaching limbs along every link of a repeated parent trunk (`repeat_on`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SegmentGene {
    pub parent: u8,
    pub kind: SegmentKind,
    pub radius: f32,
    pub angle: f32,
    pub spacing: f32,
    pub stiffness: f32,
    pub muscle_channel: u8,
    pub muscle_gain: f32,
    pub mirror: bool,
    pub mirror_phase: i8,
    #[serde(default = "default_one_u8")]
    pub repeat: u8,
    #[serde(default = "default_scale")]
    pub scale: f32,
    #[serde(default)]
    pub bend: f32,
    #[serde(default = "default_one_u8")]
    pub radial: u8,
    #[serde(default)]
    pub repeat_on: bool,
}

impl SegmentGene {
    pub fn sanitize(&mut self, index: usize) {
        if index == 0 {
            self.parent = 0;
            self.angle = 0.0;
            self.mirror = false;
            self.radial = 1;
            self.repeat_on = false;
        } else {
            self.parent = (self.parent as usize).min(index - 1) as u8;
            self.angle = wrap_angle(sanitize_f32(self.angle, 0.0, -PI, PI));
            self.radial = sanitize_radial(self.radial);
        }
        self.radius = sanitize_f32(self.radius, 6.0, 2.2, 20.0);
        self.spacing = sanitize_f32(self.spacing, 0.78, 0.52, 0.98);
        self.stiffness = sanitize_f32(self.stiffness, 1.0, 0.35, 2.2);
        self.muscle_channel %= BRAIN_OUTPUTS as u8;
        self.muscle_gain = sanitize_f32(self.muscle_gain, 0.4, -1.2, 1.2);
        self.mirror_phase = if self.mirror_phase < 0 { -1 } else { 1 };
        self.repeat = self.repeat.clamp(1, 8);
        self.scale = sanitize_f32(self.scale, 0.85, 0.58, 1.12);
        self.bend = sanitize_f32(self.bend, 0.0, -0.55, 0.55);
    }
}

/// Expanded concrete segment produced by developing the body genome.
#[derive(Clone, Debug)]
pub struct BodyPlanSegment {
    pub parent: i16,
    pub kind: SegmentKind,
    pub radius: f32,
    pub rest_angle: f32,
    pub spacing: f32,
    pub stiffness: f32,
    pub muscle_channel: u8,
    pub muscle_gain: f32,
    pub hue_offset: f32,
    pub depth: u8,
}

/// Small leaky recurrent neural network genome.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrainGenome {
    pub hidden: u8,
    /// Leak rates in [0.05, 0.95] per hidden neuron.
    pub leak: Vec<f32>,
    /// Biases per hidden neuron.
    pub bias: Vec<f32>,
    /// Input-to-hidden weights: `hidden * BRAIN_INPUTS`.
    pub w_in: Vec<f32>,
    /// Hidden-to-hidden recurrent weights: `hidden * hidden`.
    pub w_rec: Vec<f32>,
    /// Hidden-to-output weights: `BRAIN_OUTPUTS * hidden`.
    pub w_out: Vec<f32>,
    /// Output biases: `BRAIN_OUTPUTS`.
    pub out_bias: Vec<f32>,
}

impl BrainGenome {
    /// Minimal quiet brain for the founding cell.
    pub fn minimal() -> Self {
        let h = 4_usize;
        Self {
            hidden: h as u8,
            leak: vec![0.35, 0.25, 0.55, 0.18],
            bias: vec![0.0; h],
            w_in: vec![0.0; h * BRAIN_INPUTS],
            w_rec: vec![0.0; h * h],
            w_out: vec![0.0; BRAIN_OUTPUTS * h],
            out_bias: vec![0.0; BRAIN_OUTPUTS],
        }
    }

    pub fn sanitize(&mut self) {
        let h = (self.hidden as usize).clamp(MIN_HIDDEN, MAX_HIDDEN);
        self.hidden = h as u8;
        self.leak.resize(h, 0.35);
        self.bias.resize(h, 0.0);
        self.w_in.resize(h * BRAIN_INPUTS, 0.0);
        self.w_rec.resize(h * h, 0.0);
        self.w_out.resize(BRAIN_OUTPUTS * h, 0.0);
        self.out_bias.resize(BRAIN_OUTPUTS, 0.0);

        for v in &mut self.leak {
            *v = sanitize_f32(*v, 0.35, 0.05, 0.95);
        }
        for v in &mut self.bias {
            *v = sanitize_f32(*v, 0.0, -3.0, 3.0);
        }
        for v in &mut self.w_in {
            *v = sanitize_f32(*v, 0.0, -4.0, 4.0);
        }
        for v in &mut self.w_rec {
            *v = sanitize_f32(*v, 0.0, -4.0, 4.0);
        }
        for v in &mut self.w_out {
            *v = sanitize_f32(*v, 0.0, -4.0, 4.0);
        }
        for v in &mut self.out_bias {
            *v = sanitize_f32(*v, 0.0, -2.0, 2.0);
        }
    }

    pub fn mutate(&mut self, rng: &mut Rng, rate: f32, structural_rate: f32) {
        let r = rate.clamp(0.0, 1.0);
        if r > 0.0 {
            let p_weight = (r * 0.48).min(0.85);
            for v in &mut self.w_in {
                if rng.chance(p_weight) {
                    *v = (*v + rng.normal_f32() * 0.58).clamp(-4.0, 4.0);
                }
            }
            for v in &mut self.w_rec {
                if rng.chance(p_weight * 1.25) {
                    *v = (*v + rng.normal_f32() * 0.74).clamp(-4.0, 4.0);
                }
            }
            for v in &mut self.w_out {
                if rng.chance(p_weight * 1.2) {
                    *v = (*v + rng.normal_f32() * 0.65).clamp(-4.0, 4.0);
                }
            }
            for v in &mut self.bias {
                if rng.chance(p_weight) {
                    *v = (*v + rng.normal_f32() * 0.3).clamp(-3.0, 3.0);
                }
            }
            for v in &mut self.out_bias {
                if rng.chance(p_weight * 0.6) {
                    *v = (*v + rng.normal_f32() * 0.25).clamp(-2.0, 2.0);
                }
            }
            for v in &mut self.leak {
                if rng.chance(p_weight * 0.6) {
                    *v = (*v + rng.normal_f32() * 0.1).clamp(0.05, 0.95);
                }
            }
        }

        if structural_rate > 0.0 && rng.chance(structural_rate * 0.30) {
            let h = self.hidden as usize;
            if h < MAX_HIDDEN && (h <= MIN_HIDDEN || rng.chance(0.58)) {
                self.add_neuron(rng);
            } else if h > MIN_HIDDEN {
                self.remove_neuron(rng);
            }
        }
        self.sanitize();
    }

    fn add_neuron(&mut self, rng: &mut Rng) {
        let old_h = self.hidden as usize;
        let new_h = old_h + 1;
        self.hidden = new_h as u8;
        self.leak.push(rng.range_f32(0.12, 0.75));
        self.bias.push(rng.normal_f32() * 0.25);
        for _ in 0..BRAIN_INPUTS {
            self.w_in.push(rng.normal_f32() * 0.35);
        }
        let mut new_rec = vec![0.0; new_h * new_h];
        for r in 0..old_h {
            for c in 0..old_h {
                new_rec[r * new_h + c] = self.w_rec[r * old_h + c];
            }
            new_rec[r * new_h + old_h] = rng.normal_f32() * 0.35;
        }
        for c in 0..new_h {
            new_rec[old_h * new_h + c] = rng.normal_f32() * 0.35;
        }
        self.w_rec = new_rec;

        let mut new_out = vec![0.0; BRAIN_OUTPUTS * new_h];
        for o in 0..BRAIN_OUTPUTS {
            for c in 0..old_h {
                new_out[o * new_h + c] = self.w_out[o * old_h + c];
            }
            new_out[o * new_h + old_h] = rng.normal_f32() * 0.3;
        }
        self.w_out = new_out;
    }

    fn remove_neuron(&mut self, rng: &mut Rng) {
        let old_h = self.hidden as usize;
        if old_h <= MIN_HIDDEN {
            return;
        }
        let drop_idx = rng.usize_below(old_h);
        let new_h = old_h - 1;
        self.hidden = new_h as u8;
        self.leak.remove(drop_idx);
        self.bias.remove(drop_idx);

        let mut new_in = Vec::with_capacity(new_h * BRAIN_INPUTS);
        for r in 0..old_h {
            if r != drop_idx {
                let start = r * BRAIN_INPUTS;
                new_in.extend_from_slice(&self.w_in[start..start + BRAIN_INPUTS]);
            }
        }
        self.w_in = new_in;

        let mut new_rec = Vec::with_capacity(new_h * new_h);
        for r in 0..old_h {
            if r == drop_idx {
                continue;
            }
            for c in 0..old_h {
                if c != drop_idx {
                    new_rec.push(self.w_rec[r * old_h + c]);
                }
            }
        }
        self.w_rec = new_rec;

        let mut new_out = Vec::with_capacity(BRAIN_OUTPUTS * new_h);
        for o in 0..BRAIN_OUTPUTS {
            for c in 0..old_h {
                if c != drop_idx {
                    new_out.push(self.w_out[o * old_h + c]);
                }
            }
        }
        self.w_out = new_out;
    }
}

/// Complete heritable genome of a creature.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Genome {
    pub segments: Vec<SegmentGene>,
    pub brain: BrainGenome,
    pub hue: f32,
    pub hue_shift: f32,
    pub child_share: f32,
}

impl Genome {
    /// The simplest viable genome: one body segment with a little leaf ability.
    pub fn first_cell() -> Self {
        Self {
            segments: vec![SegmentGene {
                parent: 0,
                kind: SegmentKind::Body,
                radius: 7.0,
                angle: 0.0,
                spacing: 0.78,
                stiffness: 1.0,
                muscle_channel: 0,
                muscle_gain: 0.5,
                mirror: false,
                mirror_phase: 1,
                repeat: 1,
                scale: 0.85,
                bend: 0.0,
                radial: 1,
                repeat_on: false,
            }],
            brain: BrainGenome::minimal(),
            hue: 0.44,
            hue_shift: 0.03,
            child_share: 0.45,
        }
    }

    pub fn sanitize(&mut self, max_segments: usize) {
        let cap = max_segments.clamp(1, 48);
        if self.segments.is_empty() {
            self.segments.push(Self::first_cell().segments[0].clone());
        }
        if self.segments.len() > cap {
            self.segments.truncate(cap);
        }
        for i in 0..self.segments.len() {
            self.segments[i].sanitize(i);
        }
        self.brain.sanitize();
        let h = sanitize_f32(self.hue, 0.44, -100.0, 100.0);
        self.hue = h - h.floor();
        self.hue_shift = sanitize_f32(self.hue_shift, 0.03, -0.18, 0.18);
        self.child_share = sanitize_f32(self.child_share, 0.45, 0.28, 0.62);
    }

    /// Develop the body genome into concrete segments, expanding serial repetition
    /// (`repeat`, `scale`, `bend`), bilateral symmetry (`mirror`), radial symmetry
    /// (`radial`), and trunk-repeated limbs (`repeat_on`).
    pub fn develop(&self, max_segments: usize) -> Vec<BodyPlanSegment> {
        let cap = max_segments.clamp(1, 48);
        let mut out: Vec<BodyPlanSegment> = Vec::with_capacity(cap.min(self.segments.len() * 4));
        // For each gene: list of (plan_index, mirror_sign: +1 or -1)
        let mut gene_nodes: Vec<Vec<(usize, i8)>> = Vec::with_capacity(self.segments.len());

        #[allow(clippy::too_many_arguments)]
        let push_chain = |out: &mut Vec<BodyPlanSegment>,
                          nodes: &mut Vec<(usize, i8)>,
                          parent_idx: i16,
                          base_r: f32,
                          start_angle: f32,
                          g: &SegmentGene,
                          sign: i8,
                          bend_override: Option<f32>,
                          gain_sign: f32,
                          channel_offset: usize,
                          hue_shift: f32| {
            let mut cur_parent = parent_idx;
            let mut cur_r = base_r.clamp(MIN_TAPER_RADIUS, 20.0);
            let reps = g.repeat.clamp(1, 8) as usize;
            let base_gain = g.muscle_gain * gain_sign;

            for k in 0..reps {
                if out.len() >= cap {
                    break;
                }
                let p_depth = if cur_parent >= 0 {
                    out[cur_parent as usize].depth
                } else {
                    0
                };
                let depth = if cur_parent < 0 {
                    0
                } else {
                    p_depth.saturating_add(1)
                };
                let ang = if k == 0 {
                    start_angle
                } else {
                    let b = bend_override.unwrap_or(g.bend * (sign as f32));
                    wrap_angle(b)
                };
                // Phase-shift muscle channel along a repeated chain so traveling waves emerge naturally.
                let ch = ((g.muscle_channel as usize + channel_offset + k) % BRAIN_OUTPUTS) as u8;
                let idx = out.len();
                out.push(BodyPlanSegment {
                    parent: cur_parent,
                    kind: g.kind,
                    radius: cur_r,
                    rest_angle: ang,
                    spacing: g.spacing,
                    stiffness: g.stiffness,
                    muscle_channel: ch,
                    muscle_gain: base_gain,
                    hue_offset: hue_shift * (depth as f32),
                    depth,
                });
                nodes.push((idx, sign));
                cur_parent = idx as i16;
                cur_r = (cur_r * g.scale).clamp(MIN_TAPER_RADIUS, 20.0);
            }
        };

        for (gi, g) in self.segments.iter().enumerate() {
            let mut nodes = Vec::new();
            if out.len() >= cap {
                gene_nodes.push(nodes);
                continue;
            }
            if gi == 0 {
                // Root gene can itself repeat into an articulated spine/worm!
                let idx0 = out.len();
                out.push(BodyPlanSegment {
                    parent: -1,
                    kind: g.kind,
                    radius: g.radius.clamp(2.2, 20.0),
                    rest_angle: 0.0,
                    spacing: g.spacing,
                    stiffness: g.stiffness,
                    muscle_channel: g.muscle_channel,
                    muscle_gain: g.muscle_gain,
                    hue_offset: 0.0,
                    depth: 0,
                });
                nodes.push((idx0, 1));
                let reps = g.repeat.clamp(1, 8) as usize;
                let mut cur_parent = idx0 as i16;
                let mut cur_r = (g.radius * g.scale).clamp(MIN_TAPER_RADIUS, 20.0);
                for k in 1..reps {
                    if out.len() >= cap {
                        break;
                    }
                    let ang = if k == 1 {
                        wrap_angle(PI + g.bend)
                    } else {
                        wrap_angle(g.bend)
                    };
                    let ch = ((g.muscle_channel as usize + k) % BRAIN_OUTPUTS) as u8;
                    let idx = out.len();
                    out.push(BodyPlanSegment {
                        parent: cur_parent,
                        kind: g.kind,
                        radius: cur_r,
                        rest_angle: ang,
                        spacing: g.spacing,
                        stiffness: g.stiffness,
                        muscle_channel: ch,
                        muscle_gain: g.muscle_gain,
                        hue_offset: self.hue_shift * (k as f32),
                        depth: k as u8,
                    });
                    nodes.push((idx, 1));
                    cur_parent = idx as i16;
                    cur_r = (cur_r * g.scale).clamp(MIN_TAPER_RADIUS, 20.0);
                }
                gene_nodes.push(nodes);
                continue;
            }

            let p_gene = (g.parent as usize).min(gene_nodes.len().saturating_sub(1));
            let parent_list = &gene_nodes[p_gene];
            if parent_list.is_empty() {
                gene_nodes.push(nodes);
                continue;
            }
            let base_parent_r = out[parent_list[0].0].radius.max(1.0);

            // Choose which parent instances this gene attaches to:
            // - `repeat_on`: attach along every link of a repeated parent trunk (centipede/fish ribs!)
            // - otherwise: if parent is bilaterally mirrored, attach to both mirrors;
            //   if parent is a chain and this gene extends axially (tail/chain), attach to its tip;
            //   else attach to parent's primary node.
            let mut targets: Vec<(usize, i8)> = Vec::new();
            let parent_has_mirror = parent_list.iter().any(|&(_, s)| s < 0);
            if g.repeat_on && parent_list.len() > 1 {
                // Attach to every link (skipping tip if very long so limbs stay balanced)
                for &t in parent_list {
                    targets.push(t);
                }
            } else if parent_has_mirror {
                // Attach to the first +1 and first -1 (or last of each mirrored branch)
                let last_pos = parent_list.iter().rfind(|&&(_, s)| s > 0).copied();
                let last_neg = parent_list.iter().rfind(|&&(_, s)| s < 0).copied();
                if let Some(t) = last_pos {
                    targets.push(t);
                }
                if let Some(t) = last_neg {
                    targets.push(t);
                }
            } else if parent_list.len() > 1 && (g.kind == SegmentKind::Tail || g.angle.abs() > 2.4)
            {
                // Attach tail/rear extension at the tip of the parent trunk
                targets.push(*parent_list.last().unwrap());
            } else {
                targets.push(parent_list[0]);
            }

            for (p_idx, p_sign) in targets {
                if out.len() >= cap {
                    break;
                }
                let p_r = out[p_idx].radius;
                let r_scale = if g.repeat_on {
                    (p_r / base_parent_r).clamp(0.45, 1.4)
                } else {
                    1.0
                };
                let eff_r = g.radius * r_scale;

                let m_rad = sanitize_radial(g.radial) as usize;
                if m_rad >= 3 && !parent_has_mirror && !g.repeat_on {
                    // Radial symmetry (rosettes, blooms, spiny urchins, starfish).
                    // Never 4 arms, and handedness is broken: even counts (6, 8) alternate
                    // opposite bends and opposite muscle signs on neighboring arms; odd counts
                    // (3, 5, 7) have zero resting bend and alternating/phase-shifted muscles.
                    let even = m_rad.is_multiple_of(2);
                    for j in 0..m_rad {
                        if out.len() >= cap {
                            break;
                        }
                        let a = wrap_angle(g.angle + (j as f32) * (TAU / m_rad as f32));
                        let arm_sign: i8 = if j.is_multiple_of(2) { 1 } else { -1 };
                        let bend_override = if even { None } else { Some(0.0) };
                        let ch_off = if even { 0 } else { j };
                        push_chain(
                            &mut out,
                            &mut nodes,
                            p_idx as i16,
                            eff_r,
                            a,
                            g,
                            arm_sign,
                            bend_override,
                            arm_sign as f32,
                            ch_off,
                            self.hue_shift,
                        );
                    }
                } else if !parent_has_mirror
                    && g.mirror
                    && g.angle.abs() > 0.14
                    && (PI - g.angle.abs()) > 0.14
                {
                    // Bilateral symmetric pair
                    push_chain(
                        &mut out,
                        &mut nodes,
                        p_idx as i16,
                        eff_r,
                        g.angle,
                        g,
                        1,
                        None,
                        1.0,
                        0,
                        self.hue_shift,
                    );
                    push_chain(
                        &mut out,
                        &mut nodes,
                        p_idx as i16,
                        eff_r,
                        -g.angle,
                        g,
                        -1,
                        None,
                        g.mirror_phase as f32,
                        0,
                        self.hue_shift,
                    );
                } else {
                    let a = wrap_angle(g.angle * (p_sign as f32));
                    let gs = if p_sign < 0 {
                        g.mirror_phase as f32
                    } else {
                        1.0
                    };
                    push_chain(
                        &mut out,
                        &mut nodes,
                        p_idx as i16,
                        eff_r,
                        a,
                        g,
                        p_sign,
                        None,
                        gs,
                        0,
                        self.hue_shift,
                    );
                }
            }
            gene_nodes.push(nodes);
        }

        if out.is_empty() {
            out.push(BodyPlanSegment {
                parent: -1,
                kind: SegmentKind::Body,
                radius: 7.0,
                rest_angle: 0.0,
                spacing: 0.78,
                stiffness: 1.0,
                muscle_channel: 0,
                muscle_gain: 0.5,
                hue_offset: 0.0,
                depth: 0,
            });
        }
        out
    }

    /// Produce a mutated offspring genome with rich developmental variation.
    pub fn mutate(&self, rng: &mut Rng, laws: &Laws) -> Self {
        let mut child = self.clone();
        let r = laws.mutation_rate;
        let sr = laws.structural_mutation_rate;

        // Global traits
        if rng.chance(r * 0.75) {
            child.hue = (child.hue + rng.normal_f32() * 0.04).rem_euclid(1.0);
        }
        if rng.chance(r * 0.45) {
            child.hue_shift = (child.hue_shift + rng.normal_f32() * 0.018).clamp(-0.18, 0.18);
        }
        if rng.chance(r * 0.40) {
            child.child_share = (child.child_share + rng.normal_f32() * 0.03).clamp(0.28, 0.62);
        }

        // Occasional whole-body allometric scaling (enables dwarf & giant clades to diverge)
        if r > 0.0 && rng.chance(r * 0.24) {
            let factor = if rng.chance(0.5) {
                rng.range_f32(1.14, 1.36)
            } else {
                rng.range_f32(0.72, 0.88)
            };
            for g in &mut child.segments {
                g.radius = (g.radius * factor).clamp(2.2, 20.0);
            }
        }

        // Per-segment parameter mutations
        for i in 0..child.segments.len() {
            let g = &mut child.segments[i];
            if rng.chance(r * 0.65) {
                g.radius = (g.radius + rng.normal_f32() * 1.05).clamp(2.2, 20.0);
            }
            if i > 0 && rng.chance(r * 0.55) {
                g.angle = wrap_angle(g.angle + rng.normal_f32() * 0.28);
            }
            if rng.chance(r * 0.35) {
                g.spacing = (g.spacing + rng.normal_f32() * 0.06).clamp(0.52, 0.98);
            }
            if rng.chance(r * 0.35) {
                g.stiffness = (g.stiffness + rng.normal_f32() * 0.15).clamp(0.35, 2.2);
            }
            if rng.chance(r * 0.50) {
                g.muscle_gain = (g.muscle_gain + rng.normal_f32() * 0.25).clamp(-1.2, 1.2);
            }
            if rng.chance(r * 0.18) {
                g.muscle_channel = (rng.next_u32() % BRAIN_OUTPUTS as u32) as u8;
            }
            if rng.chance(r * 0.35) {
                g.scale = (g.scale + rng.normal_f32() * 0.07).clamp(0.58, 1.12);
            }
            if rng.chance(r * 0.30) {
                g.bend = (g.bend + rng.normal_f32() * 0.09).clamp(-0.55, 0.55);
            }
            if i > 0 && rng.chance(r * 0.14) {
                g.mirror = !g.mirror;
            }
            if i > 0 && rng.chance(r * 0.14) {
                g.mirror_phase = -g.mirror_phase;
            }
        }

        // Structural & developmental body mutations
        if sr > 0.0 && rng.chance(sr) {
            let max_seg = laws.max_segments as usize;
            let current_expanded = child.develop(max_seg).len();
            let roll = rng.next_f32();

            if roll < 0.44 && current_expanded < max_seg && child.segments.len() < max_seg {
                // Add a new segment or developmental motif (chain, bilateral pair, radial ring, or trunk limbs)
                let parent = rng.usize_below(child.segments.len());
                let parent_r = child.segments[parent].radius;
                let parent_rep = child.segments[parent].repeat;
                let kind = SegmentKind::random(rng);

                let motif = rng.next_f32();
                let (angle, mirror, repeat, scale, radial, repeat_on) =
                    if parent_rep >= 2 && motif < 0.35 {
                        // Repeated bilateral limbs/fins/leaves along a segmented trunk
                        let a = rng.range_f32(0.75, 2.15);
                        (a, true, 1, 0.85, 1, true)
                    } else if motif < 0.55 {
                        // Tapered serial chain (long worm trunk or articulated fish tail)
                        let a = if kind == SegmentKind::Tail || rng.chance(0.65) {
                            PI
                        } else {
                            0.0
                        };
                        let rep = (2 + rng.usize_below(4)) as u8;
                        let sc = rng.range_f32(0.72, 0.90);
                        (a, false, rep, sc, 1, false)
                    } else if motif < 0.72 {
                        // Radial symmetry (rosettes, blooms, spiny urchins: 3, 5, 6, 7, or 8 — never 4)
                        let rad = RADIAL_COUNTS[rng.usize_below(RADIAL_COUNTS.len())];
                        let rep = if rad <= 5 && rng.chance(0.35) { 2 } else { 1 };
                        (
                            rng.range_f32(-PI, PI),
                            false,
                            rep,
                            rng.range_f32(0.70, 0.90),
                            rad,
                            false,
                        )
                    } else {
                        // Axial organ (head mouth/eye/spike or rear tail) or bilateral pair
                        let axial = rng.chance(0.45);
                        let a = if axial {
                            if kind == SegmentKind::Tail {
                                PI
                            } else if matches!(
                                kind,
                                SegmentKind::Mouth | SegmentKind::Eye | SegmentKind::Spike
                            ) {
                                0.0
                            } else if rng.chance(0.55) {
                                PI
                            } else {
                                0.0
                            }
                        } else {
                            rng.range_f32(0.35, 2.55) * if rng.chance(0.5) { 1.0 } else { -1.0 }
                        };
                        let mir = !axial && rng.chance(0.80);
                        (a, mir, 1, 0.85, 1, false)
                    };

                let taper = match kind {
                    SegmentKind::Tail => rng.range_f32(0.55, 0.82),
                    SegmentKind::Eye => rng.range_f32(0.38, 0.62),
                    SegmentKind::Spike => rng.range_f32(0.42, 0.72),
                    SegmentKind::Mouth => rng.range_f32(0.46, 0.80),
                    _ => rng.range_f32(0.58, 1.08),
                };
                let radius = (parent_r * taper).clamp(2.2, 18.0);
                let mirror_phase = if rng.chance(0.5) { 1 } else { -1 };
                child.segments.push(SegmentGene {
                    parent: parent as u8,
                    kind,
                    radius,
                    angle,
                    spacing: rng.range_f32(0.66, 0.88),
                    stiffness: rng.range_f32(0.7, 1.4),
                    muscle_channel: (rng.next_u32() % BRAIN_OUTPUTS as u32) as u8,
                    muscle_gain: rng.range_f32(-0.95, 0.95),
                    mirror,
                    mirror_phase,
                    repeat,
                    scale,
                    bend: if repeat > 1 {
                        rng.range_f32(-0.18, 0.18)
                    } else {
                        0.0
                    },
                    radial,
                    repeat_on,
                });
            } else if roll < 0.68 {
                // Mutate developmental repeat / radial / repeat_on on an existing gene
                let idx = rng.usize_below(child.segments.len());
                let g = &mut child.segments[idx];
                let droll = rng.next_f32();
                if droll < 0.55 {
                    if g.repeat < 8 && (g.repeat == 1 || rng.chance(0.55)) {
                        g.repeat += 1;
                    } else if g.repeat > 1 {
                        g.repeat -= 1;
                    }
                } else if droll < 0.82 && idx > 0 {
                    if g.radial == 1 {
                        g.radial = RADIAL_COUNTS[rng.usize_below(RADIAL_COUNTS.len())];
                    } else if rng.chance(0.45) {
                        g.radial = 1;
                    } else {
                        let cur_pos = RADIAL_COUNTS
                            .iter()
                            .position(|&c| c == sanitize_radial(g.radial))
                            .unwrap_or(0);
                        let next_pos = if rng.chance(0.5) {
                            (cur_pos + 1).min(RADIAL_COUNTS.len() - 1)
                        } else {
                            cur_pos.saturating_sub(1)
                        };
                        g.radial = RADIAL_COUNTS[next_pos];
                    }
                } else if idx > 0 {
                    g.repeat_on = !g.repeat_on;
                }
            } else if roll < 0.84 && child.segments.len() > 1 {
                // Change an existing segment's kind
                let idx = if rng.chance(0.85) {
                    1 + rng.usize_below(child.segments.len() - 1)
                } else {
                    0
                };
                child.segments[idx].kind = SegmentKind::random(rng);
            } else if child.segments.len() > 1 {
                // Remove a leaf gene in the gene tree
                let mut has_child = vec![false; child.segments.len()];
                for g in child.segments.iter().skip(1) {
                    let p = g.parent as usize;
                    if p < has_child.len() {
                        has_child[p] = true;
                    }
                }
                let leaves: Vec<usize> = (1..child.segments.len())
                    .filter(|&i| !has_child[i])
                    .collect();
                if !leaves.is_empty() {
                    let drop = leaves[rng.usize_below(leaves.len())];
                    child.segments.remove(drop);
                    for (idx, g) in child.segments.iter_mut().enumerate().skip(1) {
                        if (g.parent as usize) > drop {
                            g.parent -= 1;
                        } else if (g.parent as usize) == drop {
                            g.parent = 0;
                        }
                        g.sanitize(idx);
                    }
                }
            }
        }

        child.brain.mutate(rng, r, sr);
        child.sanitize(laws.max_segments as usize);
        child
    }

    /// Genetic distance between two genomes for cladistic species clustering.
    pub fn distance(&self, other: &Self, max_segments: usize) -> f32 {
        let a = self.develop(max_segments);
        let b = other.develop(max_segments);

        let mut hist_a = [0.0_f32; SegmentKind::COUNT];
        let mut hist_b = [0.0_f32; SegmentKind::COUNT];
        let mut area_a = 0.0_f32;
        let mut area_b = 0.0_f32;
        for s in &a {
            let ar = s.radius * s.radius;
            hist_a[s.kind as usize] += ar;
            area_a += ar;
        }
        for s in &b {
            let ar = s.radius * s.radius;
            hist_b[s.kind as usize] += ar;
            area_b += ar;
        }

        let mut comp_d = 0.0_f32;
        for k in 0..SegmentKind::COUNT {
            let fa = if area_a > 0.0 {
                hist_a[k] / area_a
            } else {
                0.0
            };
            let fb = if area_b > 0.0 {
                hist_b[k] / area_b
            } else {
                0.0
            };
            comp_d += (fa - fb).abs();
        }

        let count_d = (a.len() as f32 - b.len() as f32).abs() * 0.16;
        let size_d = (area_a.sqrt() - area_b.sqrt()).abs() * 0.04;

        let sym_a = self.segments.iter().filter(|g| g.mirror).count() as f32;
        let sym_b = other.segments.iter().filter(|g| g.mirror).count() as f32;
        let rad_a = self
            .segments
            .iter()
            .map(|g| g.radial.saturating_sub(1) as f32)
            .sum::<f32>();
        let rad_b = other
            .segments
            .iter()
            .map(|g| g.radial.saturating_sub(1) as f32)
            .sum::<f32>();
        let rep_a = self
            .segments
            .iter()
            .map(|g| g.repeat.saturating_sub(1) as f32)
            .sum::<f32>();
        let rep_b = other
            .segments
            .iter()
            .map(|g| g.repeat.saturating_sub(1) as f32)
            .sum::<f32>();
        let plan_d = (sym_a - sym_b).abs() * 0.10
            + (rad_a - rad_b).abs() * 0.12
            + (rep_a - rep_b).abs() * 0.08;

        let n_in = self.brain.w_in.len().min(other.brain.w_in.len());
        let mut bw = 0.0_f32;
        for i in 0..n_in {
            bw += (self.brain.w_in[i] - other.brain.w_in[i]).abs();
        }
        let n_out = self.brain.w_out.len().min(other.brain.w_out.len());
        for i in 0..n_out {
            bw += (self.brain.w_out[i] - other.brain.w_out[i]).abs();
        }
        let brain_d = if n_in + n_out > 0 {
            bw / ((n_in + n_out) as f32) * 0.40
        } else {
            0.0
        } + (self.brain.hidden as f32 - other.brain.hidden as f32).abs() * 0.10;

        let dh = (self.hue - other.hue).abs();
        let hue_d = dh.min(1.0 - dh) * 0.30;

        comp_d * 1.15 + count_d + size_d + plan_d + brain_d + hue_d
    }

    /// Parse a genome from untrusted JSON, sanitizing every field.
    pub fn from_json_lenient(json: &str, max_segments: usize) -> Option<Self> {
        let mut g: Self = serde_json::from_str(json).ok()?;
        g.sanitize(max_segments);
        Some(g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_cell_is_single_body_segment() {
        let g = Genome::first_cell();
        let plan = g.develop(28);
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].kind, SegmentKind::Body);
    }

    #[test]
    fn bilateral_mirror_doubles_off_axis_segments() {
        let mut g = Genome::first_cell();
        g.segments.push(SegmentGene {
            parent: 0,
            kind: SegmentKind::Leaf,
            radius: 5.0,
            angle: 1.1,
            spacing: 0.8,
            stiffness: 1.0,
            muscle_channel: 1,
            muscle_gain: 0.4,
            mirror: true,
            mirror_phase: -1,
            repeat: 1,
            scale: 0.85,
            bend: 0.0,
            radial: 1,
            repeat_on: false,
        });
        let plan = g.develop(28);
        assert_eq!(plan.len(), 3);
        assert!((plan[1].rest_angle + plan[2].rest_angle).abs() < 1e-6);
        assert!((plan[1].muscle_gain + plan[2].muscle_gain).abs() < 1e-6);
    }

    #[test]
    fn serial_repeat_and_radial_and_trunk_limbs_develop_cleanly() {
        // Tapered worm trunk (4 segments) with repeated bilateral limbs along every trunk link
        let mut g = Genome::first_cell();
        g.segments[0].repeat = 4;
        g.segments[0].scale = 0.82;
        g.segments.push(SegmentGene {
            parent: 0,
            kind: SegmentKind::Leaf,
            radius: 4.5,
            angle: 1.4,
            spacing: 0.78,
            stiffness: 1.0,
            muscle_channel: 0,
            muscle_gain: 0.4,
            mirror: true,
            mirror_phase: -1,
            repeat: 1,
            scale: 0.85,
            bend: 0.0,
            radial: 1,
            repeat_on: true,
        });
        let plan = g.develop(28);
        assert_eq!(plan.len(), 4 + 8);
        assert!(plan[3].radius < plan[0].radius * 0.65);

        // Radial spiny urchin (1 core + 6 radial spikes)
        let mut u = Genome::first_cell();
        u.segments.push(SegmentGene {
            parent: 0,
            kind: SegmentKind::Spike,
            radius: 4.0,
            angle: 0.0,
            spacing: 0.75,
            stiffness: 1.0,
            muscle_channel: 0,
            muscle_gain: 0.2,
            mirror: false,
            mirror_phase: 1,
            repeat: 1,
            scale: 0.85,
            bend: 0.0,
            radial: 6,
            repeat_on: false,
        });
        let uplan = u.develop(28);
        assert_eq!(uplan.len(), 7);
    }

    #[test]
    fn mutation_respects_bounds_and_zero_rate() {
        let laws = Laws {
            mutation_rate: 0.0,
            structural_mutation_rate: 0.0,
            ..Laws::default()
        };
        let mut rng = Rng::new(7);
        let base = Genome::first_cell();
        let same = base.mutate(&mut rng, &laws);
        assert_eq!(base, same);

        let active_laws = Laws {
            mutation_rate: 0.8,
            structural_mutation_rate: 0.8,
            ..Laws::default()
        };
        let mut g = base;
        for _ in 0..40 {
            g = g.mutate(&mut rng, &active_laws);
            let plan = g.develop(active_laws.max_segments as usize);
            assert!(!plan.is_empty());
            assert!(plan.len() <= active_laws.max_segments as usize);
        }
    }

    #[test]
    fn radial_never_grows_four_arms_or_chiral_pinwheels() {
        // 1) sanitize_radial never emits 4 for any u8 input
        for v in 0..=255u8 {
            let s = sanitize_radial(v);
            assert!(
                matches!(s, 1 | 3 | 5 | 6 | 7 | 8),
                "sanitize_radial({v}) = {s} must never be 4"
            );
        }
        assert_eq!(sanitize_radial(4), 5);

        // 2) JSON deserialization with radial: 4 sanitizes to 5 with zero resting bend
        let mut g4 = Genome::first_cell();
        g4.segments.push(SegmentGene {
            parent: 0,
            kind: SegmentKind::Leaf,
            radius: 5.0,
            angle: 0.0,
            spacing: 0.8,
            stiffness: 1.0,
            muscle_channel: 0,
            muscle_gain: 0.8,
            mirror: false,
            mirror_phase: 1,
            repeat: 3,
            scale: 0.85,
            bend: 0.42,
            radial: 4,
            repeat_on: false,
        });
        let raw_json = serde_json::to_string(&g4).unwrap();
        let parsed = Genome::from_json_lenient(&raw_json, 24).unwrap();
        assert_eq!(parsed.segments[1].radial, 5);
        let plan4 = parsed.develop(24);
        // 1 root + 5 arms * 3 segments = 16 segments (NOT 1 + 4*3 = 13)
        assert_eq!(plan4.len(), 16);
        // Odd radial count (5): every repeated arm link (k >= 1) has zero resting bend
        for seg in plan4.iter().skip(1) {
            if seg.depth >= 2 {
                assert!(
                    seg.rest_angle.abs() < 1e-6,
                    "odd radial arm must have zero resting bend, got {}",
                    seg.rest_angle
                );
            }
        }
        // Muscles on arms must not all have the same sign
        let root_children: Vec<&BodyPlanSegment> = plan4.iter().filter(|s| s.parent == 0).collect();
        assert_eq!(root_children.len(), 5);
        let has_pos = root_children.iter().any(|s| s.muscle_gain > 0.0);
        let has_neg = root_children.iter().any(|s| s.muscle_gain < 0.0);
        assert!(
            has_pos && has_neg,
            "radial arm muscles must break handedness"
        );

        // 3) Even radial count (6): neighboring arms alternate bend & muscle sign
        let mut g6 = Genome::first_cell();
        g6.segments.push(SegmentGene {
            parent: 0,
            kind: SegmentKind::Leaf,
            radius: 4.5,
            angle: 0.2,
            spacing: 0.8,
            stiffness: 1.0,
            muscle_channel: 1,
            muscle_gain: 0.7,
            mirror: false,
            mirror_phase: 1,
            repeat: 3,
            scale: 0.85,
            bend: 0.35,
            radial: 6,
            repeat_on: false,
        });
        let plan6 = g6.develop(24);
        let arms6: Vec<usize> = plan6
            .iter()
            .enumerate()
            .filter(|(_, s)| s.parent == 0)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(arms6.len(), 6);
        for j in 0..6 {
            let next = (j + 1) % 6;
            let g_a = plan6[arms6[j]].muscle_gain;
            let g_b = plan6[arms6[next]].muscle_gain;
            assert!(
                g_a * g_b <= 0.0,
                "neighboring even radial arms must have opposing muscle sign"
            );
            // Child link (k=1) of each arm must have opposing resting bend
            let child_a = plan6.iter().find(|s| s.parent == arms6[j] as i16).unwrap();
            let child_b = plan6
                .iter()
                .find(|s| s.parent == arms6[next] as i16)
                .unwrap();
            assert!(
                child_a.rest_angle * child_b.rest_angle <= 0.0,
                "neighboring even radial arms must bend in opposite directions"
            );
        }

        // 4) Fuzz hundreds of random & heavily mutated genomes across many seeds
        let laws = Laws {
            mutation_rate: 0.9,
            structural_mutation_rate: 0.9,
            max_segments: 24,
            ..Laws::default()
        };
        let mut radial_seen = 0_usize;
        for seed in 1..=200u64 {
            let mut rng = Rng::new(seed * 7919 + 13);
            let mut g = Genome::first_cell();
            for _ in 0..25 {
                g = g.mutate(&mut rng, &laws);
                for seg in &g.segments {
                    assert_ne!(seg.radial, 4, "mutated genome produced radial == 4");
                }
                let plan = g.develop(laws.max_segments as usize);
                // Check every node: never 4 roughly equal-spaced arms bending in the same direction
                let has_radial = g.segments.iter().skip(1).any(|s| s.radial >= 3);
                if has_radial {
                    radial_seen += 1;
                }
                for p_idx in 0..plan.len() {
                    let direct: Vec<usize> = plan
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| s.parent == p_idx as i16)
                        .map(|(i, _)| i)
                        .collect();
                    if direct.len() == 4 {
                        // Check if the 4 direct children are roughly 90 deg apart (a 4-arm cross)
                        let mut angs: Vec<f32> =
                            direct.iter().map(|&i| plan[i].rest_angle).collect();
                        angs.sort_by(|a, b| a.partial_cmp(b).unwrap());
                        let mut equal_cross = true;
                        for j in 0..4 {
                            let gap = if j < 3 {
                                angs[j + 1] - angs[j]
                            } else {
                                (angs[0] + TAU) - angs[3]
                            };
                            if (gap - PI * 0.5).abs() > 0.35 {
                                equal_cross = false;
                                break;
                            }
                        }
                        if equal_cross {
                            let arm_bends: Vec<f32> = direct
                                .iter()
                                .filter_map(|&ai| {
                                    plan.iter()
                                        .find(|s| s.parent == ai as i16)
                                        .map(|c| c.rest_angle)
                                })
                                .collect();
                            if arm_bends.len() == 4 {
                                let all_pos = arm_bends.iter().all(|&b| b > 0.05 && b < PI - 0.1);
                                let all_neg =
                                    arm_bends.iter().all(|&b| b < -0.05 && b > -(PI - 0.1));
                                assert!(
                                    !(all_pos || all_neg),
                                    "seed {seed}: 4 equal-spaced arms on parent {p_idx} all bent same way: {arm_bends:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(
            radial_seen > 50,
            "expected many radial genomes during fuzzing, saw {radial_seen}"
        );
    }
}
