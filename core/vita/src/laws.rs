//! Physical, ecological, and evolutionary laws.
//!
//! Loaded from JSON, patchable while running, clamped to safe bounds,
//! and resilient to missing, unknown, or malformed fields.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::math::sanitize_f32;

/// Every constant that shapes life in Vita.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Laws {
    // World & physics
    pub world_width: f32,
    pub world_height: f32,
    pub dt: f32,
    pub water_drag: f32,
    pub anisotropy: f32,
    pub body_anisotropy: f32,
    pub joint_stiffness: f32,
    pub joint_damping: f32,
    pub muscle_strength: f32,
    pub fin_flex: f32,
    pub collision_push: f32,
    pub wall_margin: f32,
    pub flow_decay: f32,
    pub temperature: f32,

    // Fields (light, nutrient, waste)
    pub light_intensity: f32,
    pub light_contrast: f32,
    pub light_drift: f32,
    pub light_shade: f32,
    pub nutrient_initial: f32,
    pub nutrient_inflow: f32,
    pub nutrient_diffusion: f32,
    pub nutrient_decay: f32,
    pub waste_diffusion: f32,
    pub waste_to_nutrient: f32,
    pub waste_toxicity: f32,
    pub corpse_return: f32,

    // Energy economy & segment abilities
    pub leaf_rate: f32,
    pub body_leaf_factor: f32,
    pub leaf_nutrient_uptake: f32,
    pub mouth_detritus_rate: f32,
    pub mouth_bite_rate: f32,
    pub predation_efficiency: f32,
    pub spike_damage: f32,
    pub spike_spill: f32,
    pub shell_armor: f32,
    pub eye_range: f32,
    pub store_capacity: f32,
    pub base_upkeep: f32,
    pub muscle_cost: f32,
    pub brain_cost: f32,
    pub growth_rate: f32,
    pub max_age: u32,

    // Reproduction, mutation & species
    pub repro_cost_factor: f32,
    pub repro_cooldown: u32,
    pub mutation_rate: f32,
    pub structural_mutation_rate: f32,
    pub max_segments: u32,
    pub max_creatures: u32,
    pub species_threshold: f32,
}

impl Default for Laws {
    fn default() -> Self {
        Self {
            // World & physics
            world_width: 1400.0,
            world_height: 900.0,
            dt: 0.25,
            water_drag: 0.055,
            anisotropy: 11.0,
            body_anisotropy: 1.0,
            joint_stiffness: 0.55,
            joint_damping: 0.22,
            muscle_strength: 3.1,
            fin_flex: 1.05,
            collision_push: 0.36,
            wall_margin: 28.0,
            flow_decay: 0.965,
            temperature: 1.0,

            // Fields
            light_intensity: 1.0,
            light_contrast: 0.84,
            light_drift: 0.00050,
            light_shade: 0.030,
            nutrient_initial: 0.14,
            nutrient_inflow: 0.000015,
            nutrient_diffusion: 0.045,
            nutrient_decay: 0.0008,
            waste_diffusion: 0.05,
            waste_to_nutrient: 0.006,
            waste_toxicity: 0.45,
            corpse_return: 0.82,

            // Energy economy & segment abilities
            leaf_rate: 0.080,
            body_leaf_factor: 0.52,
            leaf_nutrient_uptake: 0.10,
            mouth_detritus_rate: 0.30,
            mouth_bite_rate: 0.78,
            predation_efficiency: 0.62,
            spike_damage: 1.25,
            spike_spill: 0.65,
            shell_armor: 0.75,
            eye_range: 175.0,
            store_capacity: 3.2,
            base_upkeep: 0.0115,
            muscle_cost: 0.00035,
            brain_cost: 0.00018,
            growth_rate: 0.0048,
            max_age: 10500,

            // Reproduction, mutation & species
            repro_cost_factor: 1.15,
            repro_cooldown: 160,
            mutation_rate: 0.16,
            structural_mutation_rate: 0.14,
            max_segments: 16,
            max_creatures: 1800,
            species_threshold: 1.30,
        }
    }
}

impl Laws {
    /// Clamp every field to a physically and numerically safe range.
    pub fn clamp(&mut self) {
        let d = Self::default();
        self.world_width = sanitize_f32(self.world_width, d.world_width, 320.0, 4000.0);
        self.world_height = sanitize_f32(self.world_height, d.world_height, 240.0, 3000.0);
        self.dt = sanitize_f32(self.dt, d.dt, 0.05, 0.5);
        self.water_drag = sanitize_f32(self.water_drag, d.water_drag, 0.005, 0.8);
        self.anisotropy = sanitize_f32(self.anisotropy, d.anisotropy, 1.0, 16.0);
        self.body_anisotropy = sanitize_f32(self.body_anisotropy, d.body_anisotropy, 1.0, 6.0);
        self.joint_stiffness = sanitize_f32(self.joint_stiffness, d.joint_stiffness, 0.05, 1.2);
        self.joint_damping = sanitize_f32(self.joint_damping, d.joint_damping, 0.02, 0.9);
        self.muscle_strength = sanitize_f32(self.muscle_strength, d.muscle_strength, 0.0, 5.0);
        self.fin_flex = sanitize_f32(self.fin_flex, d.fin_flex, 0.0, 1.5);
        self.collision_push = sanitize_f32(self.collision_push, d.collision_push, 0.0, 1.5);
        self.wall_margin = sanitize_f32(self.wall_margin, d.wall_margin, 8.0, 120.0);
        self.flow_decay = sanitize_f32(self.flow_decay, d.flow_decay, 0.8, 0.999);
        self.temperature = sanitize_f32(self.temperature, d.temperature, 0.2, 2.5);

        self.light_intensity = sanitize_f32(self.light_intensity, d.light_intensity, 0.0, 4.0);
        self.light_contrast = sanitize_f32(self.light_contrast, d.light_contrast, 0.0, 1.0);
        self.light_drift = sanitize_f32(self.light_drift, d.light_drift, 0.0, 0.01);
        self.light_shade = sanitize_f32(self.light_shade, d.light_shade, 0.0, 0.08);
        self.nutrient_initial = sanitize_f32(self.nutrient_initial, d.nutrient_initial, 0.0, 3.0);
        self.nutrient_inflow = sanitize_f32(self.nutrient_inflow, d.nutrient_inflow, 0.0, 0.02);
        self.nutrient_diffusion =
            sanitize_f32(self.nutrient_diffusion, d.nutrient_diffusion, 0.0, 0.24);
        self.nutrient_decay = sanitize_f32(self.nutrient_decay, d.nutrient_decay, 0.0, 0.05);
        self.waste_diffusion = sanitize_f32(self.waste_diffusion, d.waste_diffusion, 0.0, 0.24);
        self.waste_to_nutrient =
            sanitize_f32(self.waste_to_nutrient, d.waste_to_nutrient, 0.0, 0.1);
        self.waste_toxicity = sanitize_f32(self.waste_toxicity, d.waste_toxicity, 0.0, 3.0);
        self.corpse_return = sanitize_f32(self.corpse_return, d.corpse_return, 0.0, 1.0);

        self.leaf_rate = sanitize_f32(self.leaf_rate, d.leaf_rate, 0.0, 0.5);
        self.body_leaf_factor = sanitize_f32(self.body_leaf_factor, d.body_leaf_factor, 0.0, 1.0);
        self.leaf_nutrient_uptake =
            sanitize_f32(self.leaf_nutrient_uptake, d.leaf_nutrient_uptake, 0.0, 1.0);
        self.mouth_detritus_rate =
            sanitize_f32(self.mouth_detritus_rate, d.mouth_detritus_rate, 0.0, 1.5);
        self.mouth_bite_rate = sanitize_f32(self.mouth_bite_rate, d.mouth_bite_rate, 0.0, 4.0);
        self.predation_efficiency =
            sanitize_f32(self.predation_efficiency, d.predation_efficiency, 0.0, 1.0);
        self.spike_damage = sanitize_f32(self.spike_damage, d.spike_damage, 0.0, 8.0);
        self.spike_spill = sanitize_f32(self.spike_spill, d.spike_spill, 0.0, 1.0);
        self.shell_armor = sanitize_f32(self.shell_armor, d.shell_armor, 0.0, 0.95);
        self.eye_range = sanitize_f32(self.eye_range, d.eye_range, 20.0, 400.0);
        self.store_capacity = sanitize_f32(self.store_capacity, d.store_capacity, 1.0, 8.0);
        self.base_upkeep = sanitize_f32(self.base_upkeep, d.base_upkeep, 0.0005, 0.2);
        self.muscle_cost = sanitize_f32(self.muscle_cost, d.muscle_cost, 0.0, 0.05);
        self.brain_cost = sanitize_f32(self.brain_cost, d.brain_cost, 0.0, 0.02);
        self.growth_rate = sanitize_f32(self.growth_rate, d.growth_rate, 0.0002, 0.05);
        self.max_age = self.max_age.clamp(500, 200_000);

        self.repro_cost_factor =
            sanitize_f32(self.repro_cost_factor, d.repro_cost_factor, 0.3, 4.0);
        self.repro_cooldown = self.repro_cooldown.clamp(20, 4000);
        self.mutation_rate = sanitize_f32(self.mutation_rate, d.mutation_rate, 0.0, 1.0);
        self.structural_mutation_rate = sanitize_f32(
            self.structural_mutation_rate,
            d.structural_mutation_rate,
            0.0,
            1.0,
        );
        self.max_segments = self.max_segments.clamp(1, 32);
        self.max_creatures = self.max_creatures.clamp(10, 4000);
        self.species_threshold =
            sanitize_f32(self.species_threshold, d.species_threshold, 0.2, 6.0);
    }

    /// Parse a full or partial JSON string into defaults + valid entries. Never fails.
    pub fn from_json_lenient(json: &str) -> Self {
        let mut laws = Self::default();
        laws.patch_json(json);
        laws
    }

    /// Apply a JSON object patch onto `self`. Ignores unknown keys, bad types, or invalid JSON.
    pub fn patch_json(&mut self, json: &str) {
        if json.trim().is_empty() {
            self.clamp();
            return;
        }
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(json) else {
            self.clamp();
            return;
        };

        macro_rules! patch_f32 {
            ($field:ident) => {
                if let Some(v) = map.get(stringify!($field)).and_then(|v| v.as_f64()) {
                    if v.is_finite() {
                        self.$field = v as f32;
                    }
                }
            };
        }
        macro_rules! patch_u32 {
            ($field:ident) => {
                if let Some(v) = map.get(stringify!($field)).and_then(|v| v.as_f64()) {
                    if v.is_finite() && v >= 0.0 {
                        self.$field = v.min(u32::MAX as f64) as u32;
                    }
                }
            };
        }

        patch_f32!(world_width);
        patch_f32!(world_height);
        patch_f32!(dt);
        patch_f32!(water_drag);
        patch_f32!(anisotropy);
        patch_f32!(body_anisotropy);
        patch_f32!(joint_stiffness);
        patch_f32!(joint_damping);
        patch_f32!(muscle_strength);
        patch_f32!(fin_flex);
        patch_f32!(collision_push);
        patch_f32!(wall_margin);
        patch_f32!(flow_decay);
        patch_f32!(temperature);

        patch_f32!(light_intensity);
        patch_f32!(light_contrast);
        patch_f32!(light_drift);
        patch_f32!(light_shade);
        patch_f32!(nutrient_initial);
        patch_f32!(nutrient_inflow);
        patch_f32!(nutrient_diffusion);
        patch_f32!(nutrient_decay);
        patch_f32!(waste_diffusion);
        patch_f32!(waste_to_nutrient);
        patch_f32!(waste_toxicity);
        patch_f32!(corpse_return);

        patch_f32!(leaf_rate);
        patch_f32!(body_leaf_factor);
        patch_f32!(leaf_nutrient_uptake);
        patch_f32!(mouth_detritus_rate);
        patch_f32!(mouth_bite_rate);
        patch_f32!(predation_efficiency);
        patch_f32!(spike_damage);
        patch_f32!(spike_spill);
        patch_f32!(shell_armor);
        patch_f32!(eye_range);
        patch_f32!(store_capacity);
        patch_f32!(base_upkeep);
        patch_f32!(muscle_cost);
        patch_f32!(brain_cost);
        patch_f32!(growth_rate);
        patch_u32!(max_age);

        patch_f32!(repro_cost_factor);
        patch_u32!(repro_cooldown);
        patch_f32!(mutation_rate);
        patch_f32!(structural_mutation_rate);
        patch_u32!(max_segments);
        patch_u32!(max_creatures);
        patch_f32!(species_threshold);

        self.clamp();
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_and_partial_laws_load_safely() {
        let json = r##"{
            "unknown_future_law": 999,
            "palette": {"field": "#5B1033"},
            "water_drag": "not-a-number",
            "world_width": -999999,
            "max_creatures": 999999999,
            "light_intensity": 2.5
        }"##;
        let laws = Laws::from_json_lenient(json);
        assert_eq!(laws.light_intensity, 2.5);
        assert_eq!(laws.world_width, 320.0);
        assert_eq!(laws.max_creatures, 4000);
        assert_eq!(laws.water_drag, Laws::default().water_drag);
    }

    #[test]
    fn invalid_json_does_not_corrupt_laws() {
        let mut laws = Laws {
            light_intensity: 1.75,
            ..Laws::default()
        };
        laws.patch_json("{not json at all");
        assert_eq!(laws.light_intensity, 1.75);
    }
}
