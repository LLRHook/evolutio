//! 2D water fields: light, nutrient, waste, and fluid flow.
//!
//! Diffuses on a regular grid and computes bilinear samples, local gradients,
//! and self-shading from photosynthetic biomass.

use crate::laws::Laws;
use crate::math::{TAU, cos_f32, sanitize_f32, sin_f32};

pub const TARGET_CELL_SIZE: f32 = 20.0;
pub const MIN_GRID: usize = 16;
pub const MAX_GRID: usize = 128;

#[derive(Clone, Debug)]
pub struct Fields {
    pub width: usize,
    pub height: usize,
    pub cell_size_x: f32,
    pub cell_size_y: f32,
    pub light_phase: f32,
    pub light: Vec<f32>,
    pub nutrient: Vec<f32>,
    pub waste: Vec<f32>,
    pub flow_x: Vec<f32>,
    pub flow_y: Vec<f32>,
    /// Accumulated photosynthetic area per cell for self-shading.
    pub shade: Vec<f32>,
}

impl Fields {
    pub fn new(laws: &Laws) -> Self {
        let width =
            ((laws.world_width / TARGET_CELL_SIZE).round() as usize).clamp(MIN_GRID, MAX_GRID);
        let height =
            ((laws.world_height / TARGET_CELL_SIZE).round() as usize).clamp(MIN_GRID, MAX_GRID);
        let len = width * height;
        let mut f = Self {
            width,
            height,
            cell_size_x: laws.world_width / width as f32,
            cell_size_y: laws.world_height / height as f32,
            light_phase: 0.0,
            light: vec![0.0; len],
            nutrient: vec![laws.nutrient_initial; len],
            waste: vec![0.0; len],
            flow_x: vec![0.0; len],
            flow_y: vec![0.0; len],
            shade: vec![0.0; len],
        };
        f.recompute_light(laws);
        f
    }

    pub fn update_dimensions(&mut self, laws: &Laws) {
        self.cell_size_x = laws.world_width / self.width as f32;
        self.cell_size_y = laws.world_height / self.height as f32;
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.width * self.height
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn cell_index(&self, x: f32, y: f32) -> usize {
        let gx = ((x / self.cell_size_x) as isize).clamp(0, self.width as isize - 1) as usize;
        let gy = ((y / self.cell_size_y) as isize).clamp(0, self.height as isize - 1) as usize;
        gy * self.width + gx
    }

    /// Clear per-step shading accumulator.
    pub fn clear_shade(&mut self) {
        self.shade.fill(0.0);
    }

    #[inline]
    pub fn add_shade(&mut self, x: f32, y: f32, area: f32) {
        let idx = self.cell_index(x, y);
        self.shade[idx] += area;
    }

    /// Effective light at (x, y) after local self-shading.
    #[inline]
    pub fn effective_light(&self, x: f32, y: f32, laws: &Laws) -> f32 {
        let idx = self.cell_index(x, y);
        let raw = self.light[idx];
        raw / (1.0 + laws.light_shade * self.shade[idx])
    }

    /// Bilinear value and (dx, dy) gradient of a scalar field.
    #[inline]
    pub fn sample_with_grad(&self, grid: &[f32], x: f32, y: f32) -> (f32, f32, f32) {
        let w = self.width;
        let h = self.height;
        let fx = (x / self.cell_size_x - 0.5).clamp(0.0, (w - 1) as f32 - 1e-4);
        let fy = (y / self.cell_size_y - 0.5).clamp(0.0, (h - 1) as f32 - 1e-4);
        let ix = fx as usize;
        let iy = fy as usize;
        let tx = fx - ix as f32;
        let ty = fy - iy as f32;
        let ix1 = (ix + 1).min(w - 1);
        let iy1 = (iy + 1).min(h - 1);

        let v00 = grid[iy * w + ix];
        let v10 = grid[iy * w + ix1];
        let v01 = grid[iy1 * w + ix];
        let v11 = grid[iy1 * w + ix1];

        let top = v00 + (v10 - v00) * tx;
        let bot = v01 + (v11 - v01) * tx;
        let val = top + (bot - top) * ty;

        let gx = ((v10 - v00) * (1.0 - ty) + (v11 - v01) * ty) / self.cell_size_x;
        let gy = ((v01 - v00) * (1.0 - tx) + (v11 - v10) * tx) / self.cell_size_y;
        (val, gx, gy)
    }

    #[inline]
    pub fn sample_flow(&self, x: f32, y: f32) -> (f32, f32) {
        let idx = self.cell_index(x, y);
        (self.flow_x[idx], self.flow_y[idx])
    }

    /// Deposit nutrient around (x, y), used for player feeding and dead bodies.
    pub fn deposit_nutrient(&mut self, x: f32, y: f32, amount: f32) {
        if !x.is_finite() || !y.is_finite() || !amount.is_finite() || amount <= 0.0 {
            return;
        }
        let clamped = amount.min(25.0);
        let idx = self.cell_index(x, y);
        let w = self.width;
        let h = self.height;
        let cx = idx % w;
        let cy = idx / w;

        // Spread gently into a 3x3 kernel so feeding looks soft and natural.
        let mut total_w = 0.0_f32;
        for dy in -1_isize..=1 {
            let ny = cy as isize + dy;
            if ny < 0 || ny >= h as isize {
                continue;
            }
            for dx in -1_isize..=1 {
                let nx = cx as isize + dx;
                if nx < 0 || nx >= w as isize {
                    continue;
                }
                let wt = if dx == 0 && dy == 0 {
                    4.0
                } else if dx == 0 || dy == 0 {
                    2.0
                } else {
                    1.0
                };
                total_w += wt;
            }
        }
        let inv = clamped / total_w.max(1.0);
        for dy in -1_isize..=1 {
            let ny = cy as isize + dy;
            if ny < 0 || ny >= h as isize {
                continue;
            }
            for dx in -1_isize..=1 {
                let nx = cx as isize + dx;
                if nx < 0 || nx >= w as isize {
                    continue;
                }
                let wt = if dx == 0 && dy == 0 {
                    4.0
                } else if dx == 0 || dy == 0 {
                    2.0
                } else {
                    1.0
                };
                let i = (ny as usize) * w + (nx as usize);
                self.nutrient[i] = (self.nutrient[i] + inv * wt).min(8.0);
            }
        }
    }

    /// Take up to `want` nutrient from the cell at (x, y). Returns amount taken.
    #[inline]
    pub fn consume_nutrient(&mut self, x: f32, y: f32, want: f32) -> f32 {
        if want <= 0.0 {
            return 0.0;
        }
        let idx = self.cell_index(x, y);
        let avail = self.nutrient[idx];
        let taken = avail.min(want);
        self.nutrient[idx] = avail - taken;
        taken
    }

    #[inline]
    pub fn add_waste(&mut self, x: f32, y: f32, amount: f32) {
        if amount <= 0.0 {
            return;
        }
        let idx = self.cell_index(x, y);
        self.waste[idx] = (self.waste[idx] + amount).min(6.0);
    }

    /// Stir water velocity around (x, y) by impulse (dx, dy).
    pub fn stir(&mut self, x: f32, y: f32, dx: f32, dy: f32) {
        if !x.is_finite() || !y.is_finite() || !dx.is_finite() || !dy.is_finite() {
            return;
        }
        let ix_f = sanitize_f32(dx, 0.0, -30.0, 30.0);
        let iy_f = sanitize_f32(dy, 0.0, -30.0, 30.0);
        let idx = self.cell_index(x, y);
        let w = self.width;
        let h = self.height;
        let cx = (idx % w) as isize;
        let cy = (idx / w) as isize;
        let rad = 3_isize;

        for oy in -rad..=rad {
            let ny = cy + oy;
            if ny < 0 || ny >= h as isize {
                continue;
            }
            for ox in -rad..=rad {
                let nx = cx + ox;
                if nx < 0 || nx >= w as isize {
                    continue;
                }
                let d2 = (ox * ox + oy * oy) as f32;
                let falloff = 1.0 / (1.0 + d2 * 0.45);
                let i = (ny as usize) * w + (nx as usize);
                self.flow_x[i] = (self.flow_x[i] + ix_f * falloff).clamp(-20.0, 20.0);
                self.flow_y[i] = (self.flow_y[i] + iy_f * falloff).clamp(-20.0, 20.0);
            }
        }
    }

    /// Recompute dappled, gently drifting microscope light field.
    pub fn recompute_light(&mut self, laws: &Laws) {
        let w = self.width;
        let h = self.height;
        let inv_w = 1.0 / w as f32;
        let inv_h = 1.0 / h as f32;
        let p = self.light_phase;
        let contrast = laws.light_contrast;
        let intensity = laws.light_intensity;

        // Three gently drifting sunlit oases; c1 starts dead-centre on the founding cell
        let c1x = 0.5 + 0.26 * sin_f32(p);
        let c1y = 0.5 + 0.24 * sin_f32(p * 0.73);
        let c2x = 0.24 + 0.20 * sin_f32(p * 0.51 + 1.2);
        let c2y = 0.30 + 0.24 * cos_f32(p * 0.63 + 0.5);
        let c3x = 0.76 + 0.20 * cos_f32(p * 0.43 + 2.4);
        let c3y = 0.70 + 0.24 * sin_f32(p * 0.57 + 1.7);

        for gy in 0..h {
            let ny = (gy as f32 + 0.5) * inv_h;
            let dy0 = ny - 0.5;
            let row = gy * w;
            for gx in 0..w {
                let nx = (gx as f32 + 0.5) * inv_w;
                let dx0 = nx - 0.5;

                // Soft radial microscope illumination (centre brighter than edges)
                let vignette = (1.0 - (dx0 * dx0 + dy0 * dy0) * 1.5).clamp(0.15, 1.0);

                // Distinct drifting sunlit oases (rewards swimming & phototaxis)
                let d1 = (nx - c1x) * (nx - c1x) + (ny - c1y) * (ny - c1y);
                let d2 = (nx - c2x) * (nx - c2x) + (ny - c2y) * (ny - c2y);
                let d3 = (nx - c3x) * (nx - c3x) + (ny - c3y) * (ny - c3y);
                let spots =
                    1.32 / (1.0 + d1 * 36.0) + 1.15 / (1.0 + d2 * 40.0) + 1.15 / (1.0 + d3 * 40.0);
                let pattern = (vignette * 0.16 + spots * 0.92).clamp(0.0, 1.55);
                let val = intensity * ((1.0 - contrast) + contrast * pattern);
                self.light[row + gx] = val.max(0.0);
            }
        }
    }

    /// Advance light drift, diffuse nutrient and waste, decay waste into nutrient, and damp flow.
    pub fn step(&mut self, laws: &Laws, step_index: u64) {
        self.light_phase += laws.light_drift * laws.temperature;
        if self.light_phase > TAU * 1000.0 {
            self.light_phase -= TAU * 1000.0;
        }
        // Recompute light every 16 steps (smooth drift, low overhead)
        if step_index.is_multiple_of(16) {
            self.recompute_light(laws);
        }

        // Diffuse fields every 2 steps with doubled rate (halves field cost, preserves dynamics)
        if step_index.is_multiple_of(2) {
            let diff_scale = laws.temperature.clamp(0.3, 2.0) * 2.0;
            let nut_d = (laws.nutrient_diffusion * diff_scale).min(0.24);
            let wst_d = (laws.waste_diffusion * diff_scale).min(0.24);

            diffuse_grid(&mut self.nutrient, self.width, nut_d);
            diffuse_grid(&mut self.waste, self.width, wst_d);

            let w2n = (laws.waste_to_nutrient * diff_scale).min(0.5);
            let inflow = laws.nutrient_inflow * 2.0;
            let decay = (laws.nutrient_decay * 2.0).min(0.5);
            let flow_decay = laws.flow_decay * laws.flow_decay;

            for i in 0..self.len() {
                let converted = self.waste[i] * w2n;
                self.waste[i] = (self.waste[i] - converted).max(0.0);
                let n = self.nutrient[i] + converted + inflow - self.nutrient[i] * decay;
                self.nutrient[i] = n.clamp(0.0, 8.0);
                self.flow_x[i] *= flow_decay;
                self.flow_y[i] *= flow_decay;
            }
        }
    }
}

fn diffuse_grid(grid: &mut [f32], w: usize, rate: f32) {
    if rate <= 0.0 {
        return;
    }
    let center = 1.0 - 4.0 * rate;
    // Only the left and upper neighbours have already been overwritten.
    // Keep their old values and repeat the edge cells at the dish walls.
    let above = &mut [0.0; MAX_GRID][..w];
    above.copy_from_slice(&grid[..w]);
    let mut rows = grid.chunks_exact_mut(w).peekable();
    while let Some(row) = rows.next() {
        let below = rows.peek();
        let mut left = row[0];
        for x in 0..w {
            let c = row[x];
            let right = row.get(x + 1).copied().unwrap_or(c);
            let down = below.map_or(c, |next| next[x]);
            let sum = left + right + above[x] + down;
            row[x] = c * center + sum * rate;
            above[x] = c;
            left = c;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Rng;

    #[test]
    fn in_place_diffusion_matches_an_unchanged_source_grid_bit_for_bit() {
        let mut rng = Rng::new(37);
        for w in MIN_GRID..=MAX_GRID {
            let h = MIN_GRID + rng.usize_below(MAX_GRID - MIN_GRID + 1);
            let mut grid: Vec<_> = (0..w * h).map(|_| rng.range_f32(0.0, 8.0)).collect();
            for rate in [0.0, 0.24, rng.range_f32(0.0, 0.24)] {
                let old = grid.clone();
                diffuse_grid(&mut grid, w, rate);
                for y in 0..h {
                    for x in 0..w {
                        let i = y * w + x;
                        let sum = old[y * w + x.saturating_sub(1)]
                            + old[y * w + (x + 1).min(w - 1)]
                            + old[y.saturating_sub(1) * w + x]
                            + old[(y + 1).min(h - 1) * w + x];
                        let expected = old[i] * (1.0 - 4.0 * rate) + sum * rate;
                        assert_eq!(
                            grid[i].to_bits(),
                            expected.to_bits(),
                            "{w}x{h} at ({x}, {y}), rate {rate}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn resizing_the_dish_preserves_the_grid_across_restore() {
        use crate::{World, decode_snapshot, encode_snapshot};

        // A live resize changes the cell size, but keeps the original grid.
        let mut world = World::new(17, Laws::default());
        world.step(31);
        world.patch_laws_json(r#"{"world_width":600,"world_height":500}"#);
        world.feed(0.0, 0.0, 4.0);
        world.stir(600.0, 500.0, 1.0, -2.0);
        let mut restored = decode_snapshot(&encode_snapshot(&world), None).unwrap();
        world.step(64);
        for _ in 0..64 {
            restored.step(1);
        }
        assert_eq!(world.state_hash(), restored.state_hash());
        assert_eq!(encode_snapshot(&world), encode_snapshot(&restored));
    }

    #[test]
    fn diffusion_conserves_mass_approximately() {
        let laws = Laws {
            nutrient_initial: 0.0,
            nutrient_inflow: 0.0,
            nutrient_decay: 0.0,
            waste_to_nutrient: 0.0,
            ..Laws::default()
        };
        let mut f = Fields::new(&laws);
        f.deposit_nutrient(700.0, 450.0, 10.0);
        let before: f32 = f.nutrient.iter().sum();
        for s in 0..20 {
            f.step(&laws, s);
        }
        let after: f32 = f.nutrient.iter().sum();
        assert!(
            (before - after).abs() < 1e-3,
            "before={before} after={after}"
        );
    }

    #[test]
    fn hostile_feed_and_stir_ignore_nans() {
        let laws = Laws::default();
        let mut f = Fields::new(&laws);
        f.deposit_nutrient(f32::NAN, f32::INFINITY, f32::NAN);
        f.stir(f32::NAN, -9999.0, f32::INFINITY, f32::NAN);
        assert!(f.nutrient.iter().all(|v| v.is_finite()));
        assert!(f.flow_x.iter().all(|v| v.is_finite()));
        assert!(f.flow_y.iter().all(|v| v.is_finite()));
    }
}
