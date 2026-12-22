//! Body and brain genomes, developmental expansion, mutation, and genetic distance.

use serde::{Deserialize, Serialize};

use crate::laws::Laws;
use crate::math::{PI, Rng, sanitize_f32, wrap_angle};

pub const BRAIN_INPUTS: usize = 14;
pub const BRAIN_OUTPUTS: usize = 4;
pub const MAX_HIDDEN: usize = 10;
pub const MIN_HIDDEN: usize = 2;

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
            Self::Leaf => 1.05,
            Self::Mouth => 1.10,
            Self::Spike => 0.92,
            Self::Tail => 0.28,
            Self::Eye => 0.72,
            Self::Shell => 0.85,
            Self::Store => 0.35,
        }
    }

    /// Relative mass density for physics inertia.
    pub fn density(self) -> f32 {
        match self {
            Self::Body => 1.0,
            Self::Leaf => 0.85,
            Self::Mouth => 1.05,
            Self::Spike => 1.2,
            Self::Tail => 0.65,
            Self::Eye => 0.8,
            Self::Shell => 1.65,
            Self::Store => 1.15,
        }
    }
}

/// One gene in the body blueprint. When `mirror` is true and `angle` is off-axis,
/// development grows a symmetric bilateral twin across the parent's axis.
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
}

impl SegmentGene {
    pub fn sanitize(&mut self, index: usize) {
        if index == 0 {
            self.parent = 0;
            self.angle = 0.0;
            self.mirror = false;
        } else {
            self.parent = (self.parent as usize).min(index - 1) as u8;
            self.angle = wrap_angle(sanitize_f32(self.angle, 0.0, -PI, PI));
        }
        self.radius = sanitize_f32(self.radius, 6.0, 3.4, 16.0);
        self.spacing = sanitize_f32(self.spacing, 0.78, 0.52, 1.08);
        self.stiffness = sanitize_f32(self.stiffness, 1.0, 0.3, 2.2);
        self.muscle_channel %= BRAIN_OUTPUTS as u8;
        self.muscle_gain = sanitize_f32(self.muscle_gain, 0.4, -1.2, 1.2);
        self.mirror_phase = if self.mirror_phase < 0 { -1 } else { 1 };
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
    /// Leak rates in [0.06, 0.95] per hidden neuron.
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
            let p_weight = (r * 0.45).min(0.8);
            for v in &mut self.w_in {
                if rng.chance(p_weight) {
                    *v = (*v + rng.normal_f32() * 0.55).clamp(-4.0, 4.0);
                }
            }
            for v in &mut self.w_rec {
                if rng.chance(p_weight * 1.25) {
                    *v = (*v + rng.normal_f32() * 0.72).clamp(-4.0, 4.0);
                }
            }
            for v in &mut self.w_out {
                if rng.chance(p_weight * 1.2) {
                    *v = (*v + rng.normal_f32() * 0.62).clamp(-4.0, 4.0);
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

        if structural_rate > 0.0 && rng.chance(structural_rate * 0.35) {
            let h = self.hidden as usize;
            if h < MAX_HIDDEN && (h <= MIN_HIDDEN || rng.chance(0.6)) {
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
                radius: 7.2,
                angle: 0.0,
                spacing: 0.80,
                stiffness: 1.0,
                muscle_channel: 0,
                muscle_gain: 0.5,
                mirror: false,
                mirror_phase: 1,
            }],
            brain: BrainGenome::minimal(),
            hue: 0.44, // pale mint family in Rheinberg wine illumination
            hue_shift: 0.03,
            child_share: 0.45,
        }
    }

    pub fn sanitize(&mut self, max_segments: usize) {
        let cap = max_segments.clamp(1, 32);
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

    /// Develop the body genome into concrete segments, expanding bilateral mirrors
    /// and respecting `max_segments`.
    pub fn develop(&self, max_segments: usize) -> Vec<BodyPlanSegment> {
        let cap = max_segments.clamp(1, 32);
        let mut out: Vec<BodyPlanSegment> = Vec::with_capacity(cap.min(self.segments.len() * 2));
        // Map gene index -> (primary_plan_index, optional_mirror_plan_index)
        let mut gene_map: Vec<(usize, Option<usize>)> = Vec::with_capacity(self.segments.len());

        for (gi, g) in self.segments.iter().enumerate() {
            if out.len() >= cap {
                break;
            }
            if gi == 0 {
                out.push(BodyPlanSegment {
                    parent: -1,
                    kind: g.kind,
                    radius: g.radius,
                    rest_angle: 0.0,
                    spacing: g.spacing,
                    stiffness: g.stiffness,
                    muscle_channel: g.muscle_channel,
                    muscle_gain: g.muscle_gain,
                    hue_offset: 0.0,
                    depth: 0,
                });
                gene_map.push((0, None));
                continue;
            }

            let p_gene = (g.parent as usize).min(gene_map.len().saturating_sub(1));
            let (p_primary, p_mirror) = gene_map[p_gene];
            let p_depth = out[p_primary].depth;
            let depth = p_depth.saturating_add(1);
            let hue_offset = self.hue_shift * (depth as f32);

            let primary_idx = out.len();
            out.push(BodyPlanSegment {
                parent: p_primary as i16,
                kind: g.kind,
                radius: g.radius,
                rest_angle: g.angle,
                spacing: g.spacing,
                stiffness: g.stiffness,
                muscle_channel: g.muscle_channel,
                muscle_gain: g.muscle_gain,
                hue_offset,
                depth,
            });

            let mut mirror_idx = None;
            if let Some(pm) = p_mirror {
                // Parent was mirrored: grow mirrored branch on the twin parent too!
                if out.len() < cap {
                    mirror_idx = Some(out.len());
                    out.push(BodyPlanSegment {
                        parent: pm as i16,
                        kind: g.kind,
                        radius: g.radius,
                        rest_angle: -g.angle,
                        spacing: g.spacing,
                        stiffness: g.stiffness,
                        muscle_channel: g.muscle_channel,
                        muscle_gain: g.muscle_gain * (g.mirror_phase as f32),
                        hue_offset,
                        depth,
                    });
                }
            } else if g.mirror && g.angle.abs() > 0.12 && (PI - g.angle.abs()) > 0.12 {
                // Bilateral pair on an axial parent
                if out.len() < cap {
                    mirror_idx = Some(out.len());
                    out.push(BodyPlanSegment {
                        parent: p_primary as i16,
                        kind: g.kind,
                        radius: g.radius,
                        rest_angle: -g.angle,
                        spacing: g.spacing,
                        stiffness: g.stiffness,
                        muscle_channel: g.muscle_channel,
                        muscle_gain: g.muscle_gain * (g.mirror_phase as f32),
                        hue_offset,
                        depth,
                    });
                }
            }
            gene_map.push((primary_idx, mirror_idx));
        }

        if out.is_empty() {
            out.push(BodyPlanSegment {
                parent: -1,
                kind: SegmentKind::Body,
                radius: 7.0,
                rest_angle: 0.0,
                spacing: 0.8,
                stiffness: 1.0,
                muscle_channel: 0,
                muscle_gain: 0.5,
                hue_offset: 0.0,
                depth: 0,
            });
        }
        out
    }

    /// Produce a mutated offspring genome.
    pub fn mutate(&self, rng: &mut Rng, laws: &Laws) -> Self {
        let mut child = self.clone();
        let r = laws.mutation_rate;
        let sr = laws.structural_mutation_rate;

        // Global traits
        if rng.chance(r * 0.7) {
            child.hue = (child.hue + rng.normal_f32() * 0.035).rem_euclid(1.0);
        }
        if rng.chance(r * 0.4) {
            child.hue_shift = (child.hue_shift + rng.normal_f32() * 0.015).clamp(-0.18, 0.18);
        }
        if rng.chance(r * 0.4) {
            child.child_share = (child.child_share + rng.normal_f32() * 0.03).clamp(0.28, 0.62);
        }

        // Per-segment parameter mutations
        for i in 0..child.segments.len() {
            let g = &mut child.segments[i];
            if rng.chance(r * 0.6) {
                g.radius = (g.radius + rng.normal_f32() * 0.75).clamp(3.4, 16.0);
            }
            if i > 0 && rng.chance(r * 0.55) {
                g.angle = wrap_angle(g.angle + rng.normal_f32() * 0.25);
            }
            if rng.chance(r * 0.35) {
                g.spacing = (g.spacing + rng.normal_f32() * 0.06).clamp(0.52, 1.08);
            }
            if rng.chance(r * 0.35) {
                g.stiffness = (g.stiffness + rng.normal_f32() * 0.15).clamp(0.3, 2.2);
            }
            if rng.chance(r * 0.5) {
                g.muscle_gain = (g.muscle_gain + rng.normal_f32() * 0.22).clamp(-1.2, 1.2);
            }
            if rng.chance(r * 0.15) {
                g.muscle_channel = (rng.next_u32() % BRAIN_OUTPUTS as u32) as u8;
            }
            if i > 0 && rng.chance(r * 0.12) {
                g.mirror = !g.mirror;
            }
            if i > 0 && rng.chance(r * 0.12) {
                g.mirror_phase = -g.mirror_phase;
            }
        }

        // Structural body mutations
        if sr > 0.0 && rng.chance(sr) {
            let max_seg = laws.max_segments as usize;
            let current_expanded = child.develop(max_seg).len();
            let roll = rng.next_f32();
            if roll < 0.52 && current_expanded < max_seg && child.segments.len() < max_seg {
                // Add a new segment (often tapered or bilaterally symmetric)
                let parent = rng.usize_below(child.segments.len());
                let parent_r = child.segments[parent].radius;
                let parent_kind = child.segments[parent].kind;
                let extending_tail = parent_kind == SegmentKind::Tail && rng.chance(0.65);
                let kind = if extending_tail {
                    SegmentKind::Tail
                } else {
                    SegmentKind::random(rng)
                };
                let axial = extending_tail || rng.chance(0.45);
                let angle = if extending_tail {
                    0.0
                } else if axial {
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
                // Natural developmental tapering: child tends to be slightly smaller than parent
                let taper = match kind {
                    SegmentKind::Tail => rng.range_f32(0.62, 0.84),
                    SegmentKind::Eye => rng.range_f32(0.45, 0.65),
                    SegmentKind::Spike => rng.range_f32(0.50, 0.75),
                    _ => rng.range_f32(0.68, 1.05),
                };
                let radius = (parent_r * taper).clamp(3.4, 14.5);
                let mirror = !axial && rng.chance(0.78);
                let mirror_phase = if rng.chance(0.5) { 1 } else { -1 };
                child.segments.push(SegmentGene {
                    parent: parent as u8,
                    kind,
                    radius,
                    angle,
                    spacing: rng.range_f32(0.68, 0.90),
                    stiffness: rng.range_f32(0.7, 1.4),
                    muscle_channel: (rng.next_u32() % BRAIN_OUTPUTS as u32) as u8,
                    muscle_gain: rng.range_f32(-0.95, 0.95),
                    mirror,
                    mirror_phase,
                });
            } else if roll < 0.76 && child.segments.len() > 1 {
                // Change an existing non-root segment's kind (or occasionally root)
                let idx = if rng.chance(0.85) {
                    1 + rng.usize_below(child.segments.len() - 1)
                } else {
                    0
                };
                child.segments[idx].kind = SegmentKind::random(rng);
            } else if roll < 0.90 && child.segments.len() > 1 {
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
            } else if child.segments.len() == 1 {
                // Single cell: occasionally mutate into a leaf or add a segment
                if rng.chance(0.65) {
                    let kind = SegmentKind::random(rng);
                    let angle = if kind == SegmentKind::Tail {
                        PI
                    } else if matches!(
                        kind,
                        SegmentKind::Mouth | SegmentKind::Eye | SegmentKind::Spike
                    ) {
                        0.0
                    } else {
                        rng.range_f32(-PI, PI)
                    };
                    child.segments.push(SegmentGene {
                        parent: 0,
                        kind,
                        radius: (child.segments[0].radius * rng.range_f32(0.55, 0.9))
                            .clamp(2.8, 12.0),
                        angle,
                        spacing: rng.range_f32(0.70, 0.90),
                        stiffness: 1.0,
                        muscle_channel: 0,
                        muscle_gain: rng.range_f32(-0.8, 0.8),
                        mirror: angle.abs() > 0.25 && (PI - angle.abs()) > 0.25 && rng.chance(0.75),
                        mirror_phase: if rng.chance(0.5) { 1 } else { -1 },
                    });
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

        // Composition distance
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

        // Segment count & size distance
        let count_d = (a.len() as f32 - b.len() as f32).abs() * 0.22;
        let size_d = (area_a.sqrt() - area_b.sqrt()).abs() * 0.045;

        // Symmetry / geometry difference
        let sym_a = self.segments.iter().filter(|g| g.mirror).count() as f32;
        let sym_b = other.segments.iter().filter(|g| g.mirror).count() as f32;
        let sym_d = (sym_a - sym_b).abs() * 0.12;

        // Brain weight distance (normalized)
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
            bw / ((n_in + n_out) as f32) * 0.45
        } else {
            0.0
        } + (self.brain.hidden as f32 - other.brain.hidden as f32).abs() * 0.12;

        // Small circular hue distance
        let dh = (self.hue - other.hue).abs();
        let hue_d = dh.min(1.0 - dh) * 0.35;

        comp_d * 1.15 + count_d + size_d + sym_d + brain_d + hue_d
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
        let plan = g.develop(16);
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
        });
        let plan = g.develop(16);
        assert_eq!(plan.len(), 3);
        assert!((plan[1].rest_angle + plan[2].rest_angle).abs() < 1e-6);
        assert!((plan[1].muscle_gain + plan[2].muscle_gain).abs() < 1e-6);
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
}
