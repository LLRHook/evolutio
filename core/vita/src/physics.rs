//! Soft-body physics, anisotropic water drag, hydrodynamic fin pitch,
//! spatial hashing, collisions, combat, and eye vision.

use crate::fields::Fields;
use crate::genome::SegmentKind;
use crate::laws::Laws;
use crate::math::{PI, Rng, atan2_f32, sincos_f32, wrap_angle};
use crate::world::Creature;

pub const COLLISION_CELL: f32 = 22.0;
pub const EYE_CELL: f32 = 72.0;

/// Reusable scratch buffers for O(N) zero-allocation spatial queries.
#[derive(Clone, Debug, Default)]
pub struct PhysicsScratch {
    pub seg_heads: Vec<i32>,
    pub seg_next: Vec<i32>,
    pub seg_owner: Vec<u32>, // packed (creature_idx << 8) | seg_idx
    pub seg_grid_w: usize,
    pub seg_grid_h: usize,

    pub eye_heads: Vec<i32>,
    pub eye_next: Vec<i32>,
    pub eye_grid_w: usize,
    pub eye_grid_h: usize,

    pub muscle_works: Vec<f32>,
}

impl PhysicsScratch {
    pub fn build_segment_grid(&mut self, creatures: &[Creature], laws: &Laws) {
        let gw = ((laws.world_width / COLLISION_CELL).ceil() as usize).clamp(4, 256);
        let gh = ((laws.world_height / COLLISION_CELL).ceil() as usize).clamp(4, 256);
        self.seg_grid_w = gw;
        self.seg_grid_h = gh;
        self.seg_heads.clear();
        self.seg_heads.resize(gw * gh, -1);
        self.seg_next.clear();
        self.seg_owner.clear();

        let inv = 1.0 / COLLISION_CELL;
        for (ci, c) in creatures.iter().enumerate() {
            if !c.alive {
                continue;
            }
            for (si, s) in c.segs.iter().enumerate() {
                let gx = ((s.x * inv) as isize).clamp(0, gw as isize - 1) as usize;
                let gy = ((s.y * inv) as isize).clamp(0, gh as isize - 1) as usize;
                let cell = gy * gw + gx;
                let entry_idx = self.seg_owner.len() as i32;
                self.seg_owner.push(((ci as u32) << 8) | (si as u32 & 0xFF));
                self.seg_next.push(self.seg_heads[cell]);
                self.seg_heads[cell] = entry_idx;
            }
        }
    }

    pub fn build_eye_grid(&mut self, creatures: &[Creature], laws: &Laws) {
        let gw = ((laws.world_width / EYE_CELL).ceil() as usize).clamp(2, 128);
        let gh = ((laws.world_height / EYE_CELL).ceil() as usize).clamp(2, 128);
        self.eye_grid_w = gw;
        self.eye_grid_h = gh;
        self.eye_heads.clear();
        self.eye_heads.resize(gw * gh, -1);
        self.eye_next.clear();
        self.eye_next.resize(creatures.len(), -1);

        let inv = 1.0 / EYE_CELL;
        for (ci, c) in creatures.iter().enumerate() {
            if !c.alive {
                continue;
            }
            let gx = ((c.cx * inv) as isize).clamp(0, gw as isize - 1) as usize;
            let gy = ((c.cy * inv) as isize).clamp(0, gh as isize - 1) as usize;
            let cell = gy * gw + gx;
            self.eye_next[ci] = self.eye_heads[cell];
            self.eye_heads[cell] = ci as i32;
        }
    }
}

/// Apply internal joint springs, angular muscles (strictly conserving linear & angular
/// momentum), water anisotropic drag, hydrodynamic fin torque, walls, and integration.
pub fn step_creature_physics(
    c: &mut Creature,
    fields: &Fields,
    laws: &Laws,
    rng: &mut Rng,
) -> (f32, f32) {
    let n = c.segs.len();
    for s in &mut c.segs {
        s.fx = 0.0;
        s.fy = 0.0;
        s.torque = 0.0;
    }

    let mut muscle_work = 0.0_f32;
    let mut tail_effort = 0.0_f32;
    let mut bend_sum = 0.0_f32;
    let mut bend_cnt = 0.0_f32;
    if !c.segs.is_empty() {
        c.segs[0].flex = 0.0;
    }

    // 1. Internal joint constraints and angular muscles (exact Newton 3rd law).
    for i in 1..n {
        let p = c.segs[i].parent as usize;
        if p >= i {
            continue;
        }
        let px = c.segs[p].x;
        let py = c.segs[p].y;
        let pvx = c.segs[p].vx;
        let pvy = c.segs[p].vy;
        let p_angle = c.segs[p].angle;
        let p_omega = c.segs[p].omega;
        let p_rad = c.segs[p].radius;

        let ix = c.segs[i].x;
        let iy = c.segs[i].y;
        let ivx = c.segs[i].vx;
        let ivy = c.segs[i].vy;
        let i_angle = c.segs[i].angle;
        let i_omega = c.segs[i].omega;
        let i_rad = c.segs[i].radius;
        let rest_angle = c.segs[i].rest_angle;
        let spacing = c.segs[i].spacing;
        let stiff = c.segs[i].stiffness;
        let kind = c.segs[i].kind;
        let m_ch = (c.segs[i].muscle_channel as usize).min(c.motor.len() - 1);
        let m_cmd = c.motor[m_ch] * c.segs[i].muscle_gain;

        let dx = ix - px;
        let dy = iy - py;
        let dist2 = dx * dx + dy * dy;
        let d0 = (p_rad + i_rad) * spacing;
        let (ux, uy, dist) = if dist2 > 1e-6 {
            let d = dist2.sqrt();
            (dx / d, dy / d, d)
        } else {
            let (s, co) = sincos_f32(p_angle + rest_angle);
            (co, s, 0.01)
        };
        let dist_safe = dist.max(d0 * 0.45).max(1.5);

        // Distance spring-damper along bond
        let rvx = ivx - pvx;
        let rvy = ivy - pvy;
        let v_par = rvx * ux + rvy * uy;
        let f_rad = ((d0 - dist) * laws.joint_stiffness * stiff - v_par * laws.joint_damping)
            .clamp(-14.0, 14.0);
        let frx = f_rad * ux;
        let fry = f_rad * uy;

        // Angular muscle spring-damper between parent orientation and bond direction.
        // Force scales with segment mass so muscles work uniformly across body sizes;
        // reaction torque `tau = f_tan * dist_safe` on parent conserves angular momentum exactly.
        let bond_angle = atan2_f32(uy, ux);
        let target_bond = wrap_angle(p_angle + rest_angle + m_cmd * 1.05);
        let err = wrap_angle(target_bond - bond_angle);
        let nx = -uy;
        let ny = ux;
        let bond_omega = (rvx * nx + rvy * ny) / dist_safe;
        let rel_omega = bond_omega - p_omega;

        let m_scale = (c.segs[i].mass + 0.35).min(2.5);
        let f_tan = ((err * laws.muscle_strength * stiff * 2.6
            - rel_omega * laws.joint_damping * 2.2)
            * m_scale)
            .clamp(-18.0, 18.0);
        let tau = f_tan * dist_safe;
        let ftx = f_tan * nx;
        let fty = f_tan * ny;

        // Apply equal-and-opposite linear forces and reaction torque on parent
        c.segs[i].fx += frx + ftx;
        c.segs[i].fy += fry + fty;
        c.segs[p].fx -= frx + ftx;
        c.segs[p].fy -= fry + fty;
        c.segs[p].torque -= tau;

        // Elastic alignment of child's own heading with its attachment bond.
        // Critically damped linear spring (Euler-stable for dt <= 0.5).
        let align_err = wrap_angle(bond_angle - i_angle);
        let (k_eff, d_eff) = if kind == SegmentKind::Tail {
            (1.6 / (1.0 + laws.fin_flex * 0.35), 2.1)
        } else {
            (2.2, 2.2)
        };
        let tau_align = ((align_err * k_eff - (i_omega - bond_omega) * d_eff) * c.segs[i].inertia)
            .clamp(-24.0, 24.0);
        c.segs[i].torque += tau_align;
        c.segs[p].torque -= tau_align;

        let effort = m_cmd.abs();
        c.segs[i].flex = m_cmd.clamp(-1.0, 1.0);
        muscle_work += effort * (0.3 + f_tan.abs() * 0.25);
        let joint_bend = wrap_angle(bond_angle - (p_angle + rest_angle));
        if kind == SegmentKind::Tail {
            tail_effort += effort;
            bend_sum += joint_bend * 1.5;
            bend_cnt += 1.5;
        } else {
            bend_sum += joint_bend * 0.5;
            bend_cnt += 0.5;
        }
    }
    c.bend_sense = if bend_cnt > 0.0 {
        (bend_sum / bend_cnt).clamp(-PI, PI)
    } else {
        0.0
    };

    // 2. External fluid drag (anisotropic resistive force theory), hydrodynamic fin pitch,
    //    thermal jitter, wall cushions, and semi-implicit Euler integration.
    let dt = laws.dt;
    let margin = laws.wall_margin;
    let w = laws.world_width;
    let h = laws.world_height;
    let temp = laws.temperature;

    for s in &mut c.segs {
        let (wx, wy) = fields.sample_flow(s.x, s.y);
        let vrx = s.vx - wx;
        let vry = s.vy - wy;
        let (sin_a, cos_a) = sincos_f32(s.angle);
        let tx = cos_a;
        let ty = sin_a;
        let nx = -sin_a;
        let ny = cos_a;

        let v_par = vrx * tx + vry * ty;
        let v_perp = vrx * nx + vry * ny;
        let speed = (vrx * vrx + vry * vry).sqrt();
        let quad = 1.0 + speed * 0.55;
        let cross = s.radius * 0.16;

        let (c_par, c_perp) = if s.kind == SegmentKind::Tail {
            (
                laws.water_drag * cross * 0.16,
                laws.water_drag * cross * laws.anisotropy,
            )
        } else {
            (
                laws.water_drag * cross * 0.48,
                laws.water_drag * cross * 0.48 * laws.body_anisotropy,
            )
        };

        let f_par = -c_par * quad * v_par;
        let f_perp = -c_perp * quad * v_perp;
        s.fx += f_par * tx + f_perp * nx;
        s.fy += f_par * ty + f_perp * ny;

        // Hydrodynamic weathervane torque on trailing tail fins:
        // center of pressure sits behind the hinge, passively pitching the flexible fin
        // to a forward-thrusting angle of attack (~20-35 deg) during lateral sweeps.
        if s.kind == SegmentKind::Tail && s.parent >= 0 {
            let max_tau = 0.78 * (1.6 / (1.0 + laws.fin_flex * 0.35)) * s.inertia;
            let raw_tau = f_perp * s.radius * 3.2 * laws.fin_flex;
            s.torque += raw_tau.clamp(-max_tau, max_tau);
        }

        // Rotational drag from water
        s.torque -= s.omega * laws.water_drag * s.inertia * 2.8;

        // Subtle Brownian thermal jitter (strongest for tiny single cells, negligible for big bodies)
        let jitter = 0.014 * temp / (s.mass + 0.5).sqrt();
        s.fx += rng.signed_f32() * jitter;
        s.fy += rng.signed_f32() * jitter;

        // Soft dish walls
        if s.x < margin {
            s.fx += (margin - s.x) * 0.14;
        } else if s.x > w - margin {
            s.fx -= (s.x - (w - margin)) * 0.14;
        }
        if s.y < margin {
            s.fy += (margin - s.y) * 0.14;
        } else if s.y > h - margin {
            s.fy -= (s.y - (h - margin)) * 0.14;
        }

        // Integrate velocity and position
        let inv_m = 1.0 / s.mass.max(0.15);
        let inv_i = 1.0 / s.inertia.max(0.8);
        s.vx = (s.vx + s.fx * inv_m * dt).clamp(-16.0, 16.0);
        s.vy = (s.vy + s.fy * inv_m * dt).clamp(-16.0, 16.0);
        s.omega = (s.omega + s.torque * inv_i * dt).clamp(-2.8, 2.8);

        s.x = (s.x + s.vx * dt).clamp(4.0, w - 4.0);
        s.y = (s.y + s.vy * dt).clamp(4.0, h - 4.0);
        s.angle = wrap_angle(s.angle + s.omega * dt);
    }

    // 3. Momentum-conserving PBD bond length enforcement so bodies never stretch.
    enforce_bond_constraints(c, laws);

    let mut sum_m = 0.0_f32;
    let mut sum_x = 0.0_f32;
    let mut sum_y = 0.0_f32;
    let mut sum_vx = 0.0_f32;
    let mut sum_vy = 0.0_f32;
    for s in &c.segs {
        sum_m += s.mass;
        sum_x += s.x * s.mass;
        sum_y += s.y * s.mass;
        sum_vx += s.vx * s.mass;
        sum_vy += s.vy * s.mass;
    }

    if sum_m > 0.0 {
        let inv = 1.0 / sum_m;
        c.cx = sum_x * inv;
        c.cy = sum_y * inv;
        c.vx = sum_vx * inv;
        c.vy = sum_vy * inv;
    }

    (muscle_work, tail_effort)
}

/// Enforce parent-child distance bounds via inverse-mass-weighted position corrections
/// and matching radial velocity projection. Preserves linear & angular momentum and COM.
pub fn enforce_bond_constraints(c: &mut Creature, laws: &Laws) {
    let n = c.segs.len();
    if n <= 1 {
        return;
    }
    let dt = laws.dt.max(0.05);
    let w = laws.world_width;
    let h = laws.world_height;

    // Two bidirectional Gauss-Seidel passes keep chains up to 48 links under ~1.18x radius sum.
    for pass in 0..4 {
        let forward = pass % 2 == 0;
        for step_k in 1..n {
            let i = if forward { step_k } else { n - step_k };
            let p = c.segs[i].parent as usize;
            if p >= i {
                continue;
            }
            let px = c.segs[p].x;
            let py = c.segs[p].y;
            let ix = c.segs[i].x;
            let iy = c.segs[i].y;
            let dx = ix - px;
            let dy = iy - py;
            let dist2 = dx * dx + dy * dy;

            let r_sum = c.segs[p].radius + c.segs[i].radius;
            let d0 = r_sum * c.segs[i].spacing;
            let d_min = d0 * 0.72;
            let d_max = (r_sum * 1.08).max(d0 * 1.06);

            if dist2 >= d_min * d_min && dist2 <= d_max * d_max {
                continue;
            }

            let (ux, uy, dist) = if dist2 > 1e-6 {
                let d = dist2.sqrt();
                (dx / d, dy / d, d)
            } else {
                let (sn, cs) = sincos_f32(c.segs[p].angle + c.segs[i].rest_angle);
                (cs, sn, 0.01)
            };

            let target = dist.clamp(d_min, d_max);
            let err = dist - target;
            let wp = 1.0 / c.segs[p].mass.max(0.15);
            let wi = 1.0 / c.segs[i].mass.max(0.15);
            let w_sum = wp + wi;
            let corr = err / w_sum;

            let dpx = ux * corr * wp;
            let dpy = uy * corr * wp;
            let dix = -ux * corr * wi;
            let diy = -uy * corr * wi;

            c.segs[p].x = (px + dpx).clamp(4.0, w - 4.0);
            c.segs[p].y = (py + dpy).clamp(4.0, h - 4.0);
            c.segs[i].x = (ix + dix).clamp(4.0, w - 4.0);
            c.segs[i].y = (iy + diy).clamp(4.0, h - 4.0);

            // Damp outward/inward relative radial velocity conservatively along the bond
            let rvx = c.segs[i].vx - c.segs[p].vx;
            let rvy = c.segs[i].vy - c.segs[p].vy;
            let v_rel = rvx * ux + rvy * uy;
            if (err > 0.0 && v_rel > 0.0) || (err < 0.0 && v_rel < 0.0) {
                let imp = (v_rel * 0.65) / w_sum;
                c.segs[p].vx = (c.segs[p].vx + ux * imp * wp).clamp(-18.0, 18.0);
                c.segs[p].vy = (c.segs[p].vy + uy * imp * wp).clamp(-18.0, 18.0);
                c.segs[i].vx = (c.segs[i].vx - ux * imp * wi).clamp(-18.0, 18.0);
                c.segs[i].vy = (c.segs[i].vy - uy * imp * wi).clamp(-18.0, 18.0);
            }
            let _ = dt;
        }
    }
}

/// Resolve soft-body collisions, touch sensing, mouth predation, and spike combat.
pub fn resolve_collisions_and_combat(
    creatures: &mut [Creature],
    scratch: &PhysicsScratch,
    fields: &mut Fields,
    laws: &Laws,
    step: u64,
    neutral_control: bool,
) {
    let gw = scratch.seg_grid_w;
    let gh = scratch.seg_grid_h;
    let inv = 1.0 / COLLISION_CELL;
    let n_creatures = creatures.len();

    for c in creatures.iter_mut() {
        c.touch_other = 0.0;
        c.touch_kin = 0.0;
    }

    // Iterate cells and check pairs within 3x3 neighborhood using canonical ordering (ci_a < ci_b)
    for ci_a in 0..n_creatures {
        if !creatures[ci_a].alive {
            continue;
        }
        let segs_a_len = creatures[ci_a].segs.len();
        for si_a in 0..segs_a_len {
            let (ax, ay, ar, a_kind, a_angle, avx, avy, a_mass, a_age, a_species, a_has_shell) = {
                let ca = &creatures[ci_a];
                let sa = &ca.segs[si_a];
                (
                    sa.x,
                    sa.y,
                    sa.radius,
                    sa.kind,
                    sa.angle,
                    sa.vx,
                    sa.vy,
                    sa.mass,
                    ca.age,
                    ca.species,
                    ca.has_shell,
                )
            };

            let gx = ((ax * inv) as isize).clamp(0, gw as isize - 1);
            let gy = ((ay * inv) as isize).clamp(0, gh as isize - 1);

            for oy in -1_isize..=1 {
                let ny = gy + oy;
                if ny < 0 || ny >= gh as isize {
                    continue;
                }
                let row = (ny as usize) * gw;
                for ox in -1_isize..=1 {
                    let nx = gx + ox;
                    if nx < 0 || nx >= gw as isize {
                        continue;
                    }
                    let mut entry = scratch.seg_heads[row + nx as usize];
                    while entry >= 0 {
                        let packed = scratch.seg_owner[entry as usize];
                        let ci_b = (packed >> 8) as usize;
                        let si_b = (packed & 0xFF) as usize;
                        entry = scratch.seg_next[entry as usize];

                        if ci_b <= ci_a || ci_b >= n_creatures || !creatures[ci_b].alive {
                            continue;
                        }
                        let (
                            bx,
                            by,
                            br,
                            b_kind,
                            b_angle,
                            bvx,
                            bvy,
                            b_mass,
                            b_age,
                            b_species,
                            b_has_shell,
                        ) = {
                            let cb = &creatures[ci_b];
                            let sb = &cb.segs[si_b];
                            (
                                sb.x,
                                sb.y,
                                sb.radius,
                                sb.kind,
                                sb.angle,
                                sb.vx,
                                sb.vy,
                                sb.mass,
                                cb.age,
                                cb.species,
                                cb.has_shell,
                            )
                        };

                        let dx = bx - ax;
                        let dy = by - ay;
                        let min_d = ar + br;
                        let dist2 = dx * dx + dy * dy;
                        if dist2 >= min_d * min_d {
                            continue;
                        }

                        let (ux, uy, dist) = if dist2 > 1e-6 {
                            let d = dist2.sqrt();
                            (dx / d, dy / d, d)
                        } else {
                            (1.0, 0.0, 0.01)
                        };
                        let overlap = min_d - dist;
                        let push = overlap * laws.collision_push;
                        let inv_sum = 1.0 / (a_mass + b_mass).max(0.2);
                        let pa = push * (b_mass * inv_sum);
                        let pb = push * (a_mass * inv_sum);

                        creatures[ci_a].segs[si_a].vx -= ux * pa;
                        creatures[ci_a].segs[si_a].vy -= uy * pa;
                        creatures[ci_b].segs[si_b].vx += ux * pb;
                        creatures[ci_b].segs[si_b].vy += uy * pb;

                        // Touch sensing
                        if a_species == b_species {
                            creatures[ci_a].touch_kin = 1.0;
                            creatures[ci_b].touch_kin = 1.0;
                        } else {
                            creatures[ci_a].touch_other = 1.0;
                            creatures[ci_b].touch_other = 1.0;
                        }

                        if neutral_control || a_age < 25 || b_age < 25 {
                            continue;
                        }

                        // Prevent cannibalizing same-species juveniles right after budding
                        let same_sp = a_species == b_species;

                        // A attacks B
                        if a_kind == SegmentKind::Mouth && (!same_sp || b_age > 120) {
                            let armor = if b_kind == SegmentKind::Shell {
                                laws.shell_armor
                            } else if b_has_shell {
                                laws.shell_armor * 0.25
                            } else {
                                0.0
                            };
                            let (sa, ca_ang) = sincos_f32(a_angle);
                            let facing = (ca_ang * ux + sa * uy).clamp(0.3, 1.0);
                            let size_ratio = (ar / br.max(1.0)).clamp(0.55, 1.25);
                            let bite = laws.mouth_bite_rate
                                * ((ar * ar) / 36.0)
                                * size_ratio
                                * facing
                                * (1.0 - armor)
                                * laws.temperature;
                            let avail = creatures[ci_b].energy.max(0.0);
                            let taken = bite.min(avail);
                            if taken > 0.0 {
                                creatures[ci_b].energy -= taken;
                                creatures[ci_b].last_attacker =
                                    Some((creatures[ci_a].id, a_species, step));
                                let gain = taken * laws.predation_efficiency;
                                let cap = creatures[ci_a].max_energy;
                                creatures[ci_a].energy = (creatures[ci_a].energy + gain).min(cap);
                            }
                        } else if a_kind == SegmentKind::Spike && !same_sp {
                            let armor = if b_kind == SegmentKind::Shell {
                                laws.shell_armor
                            } else if b_has_shell {
                                laws.shell_armor * 0.25
                            } else {
                                0.0
                            };
                            let (sa, ca_ang) = sincos_f32(a_angle);
                            let approach = ((avx - bvx) * ca_ang + (avy - bvy) * sa).max(0.0);
                            let dmg = laws.spike_damage
                                * ((ar * ar) / 36.0)
                                * (0.35 + approach * 0.9)
                                * (1.0 - armor)
                                * laws.temperature;
                            let avail = creatures[ci_b].energy.max(0.0);
                            let dealt = dmg.min(avail);
                            if dealt > 0.0 {
                                creatures[ci_b].energy -= dealt;
                                creatures[ci_b].last_attacker =
                                    Some((creatures[ci_a].id, a_species, step));
                                fields.deposit_nutrient(bx, by, dealt * laws.spike_spill * 0.20);
                            }
                        }

                        // B attacks A
                        if b_kind == SegmentKind::Mouth && (!same_sp || a_age > 120) {
                            let armor = if a_kind == SegmentKind::Shell {
                                laws.shell_armor
                            } else if a_has_shell {
                                laws.shell_armor * 0.25
                            } else {
                                0.0
                            };
                            let (sb, cb_ang) = sincos_f32(b_angle);
                            let facing = (cb_ang * (-ux) + sb * (-uy)).clamp(0.3, 1.0);
                            let size_ratio = (br / ar.max(1.0)).clamp(0.55, 1.25);
                            let bite = laws.mouth_bite_rate
                                * ((br * br) / 36.0)
                                * size_ratio
                                * facing
                                * (1.0 - armor)
                                * laws.temperature;
                            let avail = creatures[ci_a].energy.max(0.0);
                            let taken = bite.min(avail);
                            if taken > 0.0 {
                                creatures[ci_a].energy -= taken;
                                creatures[ci_a].last_attacker =
                                    Some((creatures[ci_b].id, b_species, step));
                                let gain = taken * laws.predation_efficiency;
                                let cap = creatures[ci_b].max_energy;
                                creatures[ci_b].energy = (creatures[ci_b].energy + gain).min(cap);
                            }
                        } else if b_kind == SegmentKind::Spike && !same_sp {
                            let armor = if a_kind == SegmentKind::Shell {
                                laws.shell_armor
                            } else if a_has_shell {
                                laws.shell_armor * 0.25
                            } else {
                                0.0
                            };
                            let (sb, cb_ang) = sincos_f32(b_angle);
                            let approach = ((bvx - avx) * cb_ang + (bvy - avy) * sb).max(0.0);
                            let dmg = laws.spike_damage
                                * ((br * br) / 36.0)
                                * (0.35 + approach * 0.9)
                                * (1.0 - armor)
                                * laws.temperature;
                            let avail = creatures[ci_a].energy.max(0.0);
                            let dealt = dmg.min(avail);
                            if dealt > 0.0 {
                                creatures[ci_a].energy -= dealt;
                                creatures[ci_a].last_attacker =
                                    Some((creatures[ci_b].id, b_species, step));
                                fields.deposit_nutrient(ax, ay, dealt * laws.spike_spill * 0.20);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Evaluate directional eye vision for creature `ci`: returns `(prey_signal, relative_angle, threat_signal)`.
pub fn sense_eyes(
    ci: usize,
    creatures: &[Creature],
    scratch: &PhysicsScratch,
    laws: &Laws,
) -> (f32, f32, f32) {
    let me = &creatures[ci];
    if !me.has_eye {
        return (0.0, 0.0, 0.0);
    }
    let gw = scratch.eye_grid_w;
    let gh = scratch.eye_grid_h;
    let inv = 1.0 / EYE_CELL;

    let mut best_prey = 0.0_f32;
    let mut best_threat = 0.0_f32;
    let mut best_angle = 0.0_f32;
    let mut best_priority = 0.0_f32;

    for s in &me.segs {
        if s.kind != SegmentKind::Eye {
            continue;
        }
        let range = laws.eye_range * (s.radius / 5.0).clamp(0.65, 1.55);
        let range2 = range * range;
        let (sin_e, cos_e) = sincos_f32(s.angle);
        let cell_r = ((range * inv).ceil() as isize).clamp(1, 5);
        let gx = ((s.x * inv) as isize).clamp(0, gw as isize - 1);
        let gy = ((s.y * inv) as isize).clamp(0, gh as isize - 1);

        for oy in -cell_r..=cell_r {
            let ny = gy + oy;
            if ny < 0 || ny >= gh as isize {
                continue;
            }
            let row = (ny as usize) * gw;
            for ox in -cell_r..=cell_r {
                let nx = gx + ox;
                if nx < 0 || nx >= gw as isize {
                    continue;
                }
                let mut other_idx = scratch.eye_heads[row + nx as usize];
                while other_idx >= 0 {
                    let oi = other_idx as usize;
                    other_idx = scratch.eye_next[oi];
                    if oi == ci || !creatures[oi].alive {
                        continue;
                    }
                    let other = &creatures[oi];
                    let dx = other.cx - s.x;
                    let dy = other.cy - s.y;
                    let d2 = dx * dx + dy * dy;
                    if d2 >= range2 || d2 < 1e-4 {
                        continue;
                    }
                    let d = d2.sqrt();
                    let ux = dx / d;
                    let uy = dy / d;
                    let forward = ux * cos_e + uy * sin_e;
                    if forward < 0.2 {
                        continue; // outside ~155 deg field of view
                    }
                    let prox = (1.0 - d / range) * forward;
                    let side = cos_e * uy - sin_e * ux; // sin of relative angle in [-1, 1]
                    let is_threat = other.species != me.species
                        && (other.has_weapon || other.total_mass > me.total_mass * 1.35);
                    if is_threat {
                        if prox > best_threat {
                            best_threat = prox;
                        }
                    } else if other.species != me.species && prox > best_prey {
                        best_prey = prox;
                    }
                    if other.species != me.species && prox > best_priority {
                        best_priority = prox;
                        best_angle = side.clamp(-1.0, 1.0);
                    }
                }
            }
        }
    }

    // Subtle bonus angle signal if facing wall closely? Keep eyes pure creature vision.
    let _ = PI;
    (best_prey, best_angle, best_threat)
}
