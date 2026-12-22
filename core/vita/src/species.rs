//! Species clustering, deterministic pronounceable names, ancestry, and events.

use serde::{Deserialize, Serialize};

use crate::genome::{Genome, SegmentKind};
use crate::laws::Laws;

pub const MAX_EVENTS: usize = 1024;
pub const MAX_STORED_SPECIES: usize = 256;

const ONSETS: [&str; 18] = [
    "v", "m", "n", "s", "l", "r", "k", "t", "p", "c", "d", "f", "z", "b", "h", "g", "th", "ch",
];
const VOWELS: [&str; 5] = ["a", "e", "i", "o", "u"];
const CODAS: [&str; 12] = ["", "", "", "", "", "n", "l", "r", "s", "m", "v", "t"];
const ENDINGS: [&str; 10] = ["a", "i", "o", "u", "ia", "is", "on", "el", "ar", "us"];

/// Live aggregated trait summary for a species.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeciesTraits {
    pub segments: f32,
    pub radius: f32,
    pub leaf: f32,
    pub mouth: f32,
    pub tail: f32,
    pub eye: f32,
    pub spike: f32,
    pub shell: f32,
    pub store: f32,
    pub hue: f32,
    pub speed: f32,
}

/// Public species summary returned by `world.species()`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeciesInfo {
    pub id: u32,
    pub name: String,
    pub parent: u32,
    pub population: u32,
    pub first_seen: u64,
    pub traits: SpeciesTraits,
}

/// Internal species record including founder genome for clustering.
#[derive(Clone, Debug)]
pub struct SpeciesRecord {
    pub id: u32,
    pub name: String,
    pub parent: u32,
    pub first_seen: u64,
    pub extinct_at: Option<u64>,
    pub population: u32,
    pub peak_population: u32,
    pub founder: Genome,
    pub traits: SpeciesTraits,
}

/// Ecological and evolutionary events drained by `world.events()`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SimEvent {
    Birth {
        step: u64,
        creature_id: u32,
        parent_id: u32,
        species: u32,
        x: f32,
        y: f32,
    },
    Death {
        step: u64,
        creature_id: u32,
        species: u32,
        cause: &'static str,
        x: f32,
        y: f32,
    },
    Kill {
        step: u64,
        killer_id: u32,
        victim_id: u32,
        killer_species: u32,
        victim_species: u32,
        x: f32,
        y: f32,
    },
    NewSpecies {
        step: u64,
        species: u32,
        parent: u32,
        name: String,
        x: f32,
        y: f32,
    },
    Extinct {
        step: u64,
        species: u32,
        name: String,
    },
    Milestone {
        step: u64,
        kind: &'static str,
        creature_id: u32,
        species: u32,
    },
}

/// Tracked notable firsts in a world's history.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Milestones {
    pub first_division: Option<u64>,
    pub first_leaf: Option<u64>,
    pub first_mouth: Option<u64>,
    pub first_tail: Option<u64>,
    pub first_used_tail: Option<u64>,
    pub first_predator: Option<u64>,
    pub first_eye: Option<u64>,
    pub first_spike: Option<u64>,
    pub first_shell: Option<u64>,
    pub first_store: Option<u64>,
}

/// Deterministic pronounceable name generator (short invented Latin/microbial style).
pub fn generate_species_name(world_seed: u64, species_id: u32, taken: &[SpeciesRecord]) -> String {
    for attempt in 0_u64..64 {
        let mut h = world_seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (species_id as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
            ^ attempt.wrapping_mul(0x94D0_49BB_1331_11EB);
        let mut next = || {
            h ^= h >> 30;
            h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
            h ^= h >> 27;
            h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
            h ^= h >> 31;
            h
        };

        let mut raw = String::with_capacity(10);
        let o1 = ONSETS[(next() as usize) % ONSETS.len()];
        let v1 = VOWELS[(next() as usize) % VOWELS.len()];
        let c1 = CODAS[(next() as usize) % CODAS.len()];
        raw.push_str(o1);
        raw.push_str(v1);
        // Avoid double letters across boundary
        let o2 = ONSETS[(next() as usize) % ONSETS.len()];
        if !c1.is_empty() && !o2.starts_with(c1) && o2.len() == 1 {
            raw.push_str(c1);
        }
        raw.push_str(o2);

        if (next() & 3) == 0 {
            let v2 = VOWELS[(next() as usize) % VOWELS.len()];
            let o3 = ONSETS[(next() as usize) % (ONSETS.len() - 2)];
            let end = ENDINGS[(next() as usize) % 6];
            raw.push_str(v2);
            raw.push_str(o3);
            raw.push_str(end);
        } else {
            let end = ENDINGS[(next() as usize) % ENDINGS.len()];
            raw.push_str(end);
        }

        // Capitalize first letter
        let mut chars = raw.chars();
        let candidate = match chars.next() {
            Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
            None => format!("Vita{species_id}"),
        };

        if !taken.iter().any(|s| s.name == candidate) {
            return candidate;
        }
    }
    format!("Vita{species_id}")
}

/// Manages species records, cladistic assignment, and bounded event queue.
#[derive(Clone, Debug)]
pub struct Ecology {
    pub world_seed: u64,
    pub next_species_id: u32,
    pub species: Vec<SpeciesRecord>,
    pub milestones: Milestones,
    pub events: Vec<SimEvent>,
}

impl Ecology {
    pub fn new(world_seed: u64, founder: &Genome, laws: &Laws) -> Self {
        let mut eco = Self {
            world_seed,
            next_species_id: 2,
            species: Vec::new(),
            milestones: Milestones::default(),
            events: Vec::with_capacity(64),
        };
        let name = generate_species_name(world_seed, 1, &[]);
        let traits = traits_from_genome(founder, laws.max_segments as usize);
        eco.species.push(SpeciesRecord {
            id: 1,
            name,
            parent: 0,
            first_seen: 0,
            extinct_at: None,
            population: 1,
            peak_population: 1,
            founder: founder.clone(),
            traits,
        });
        eco
    }

    pub fn push_event(&mut self, ev: SimEvent) {
        if self.events.len() >= MAX_EVENTS {
            // Keep newer events by dropping oldest quarter in bulk
            let drop_n = MAX_EVENTS / 4;
            self.events.drain(0..drop_n);
        }
        self.events.push(ev);
    }

    pub fn drain_events(&mut self) -> Vec<SimEvent> {
        core::mem::take(&mut self.events)
    }

    pub fn species_name(&self, id: u32) -> &str {
        self.species
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.name.as_str())
            .unwrap_or("Unknown")
    }

    /// Assign a newborn to its parent species or found a new clade when beyond threshold.
    pub fn classify_offspring(
        &mut self,
        parent_species: u32,
        genome: &Genome,
        step: u64,
        x: f32,
        y: f32,
        laws: &Laws,
    ) -> u32 {
        let max_seg = laws.max_segments as usize;
        let threshold = laws.species_threshold;

        // Check distance to parent species founder first
        if let Some(parent_rec) = self.species.iter().find(|s| s.id == parent_species)
            && genome.distance(&parent_rec.founder, max_seg) <= threshold
        {
            return parent_species;
        }

        // Check if child fits tightly into another currently living species (prevents duplicate splits)
        let mut best_id = None;
        let mut best_dist = threshold * 0.85;
        for sp in &self.species {
            if sp.population == 0 {
                continue;
            }
            let d = genome.distance(&sp.founder, max_seg);
            if d < best_dist {
                best_dist = d;
                best_id = Some(sp.id);
            }
        }
        if let Some(id) = best_id {
            return id;
        }

        // Found a new species
        let id = self.next_species_id;
        self.next_species_id = self.next_species_id.saturating_add(1);
        let name = generate_species_name(self.world_seed, id, &self.species);
        let traits = traits_from_genome(genome, max_seg);
        self.species.push(SpeciesRecord {
            id,
            name: name.clone(),
            parent: parent_species,
            first_seen: step,
            extinct_at: None,
            population: 1,
            peak_population: 1,
            founder: genome.clone(),
            traits,
        });
        self.push_event(SimEvent::NewSpecies {
            step,
            species: id,
            parent: parent_species,
            name,
            x,
            y,
        });
        self.prune_minor_extinct();
        id
    }

    fn prune_minor_extinct(&mut self) {
        if self.species.len() <= MAX_STORED_SPECIES {
            return;
        }
        // Keep root (id == 1), all living species, and highest-peak historical clades.
        self.species
            .retain(|s| s.id == 1 || s.population > 0 || s.peak_population >= 8);
        if self.species.len() > MAX_STORED_SPECIES {
            // Drop oldest extinct minor clades
            let mut removed = 0;
            let need = self.species.len() - MAX_STORED_SPECIES;
            self.species.retain(|s| {
                if removed < need && s.id != 1 && s.population == 0 {
                    removed += 1;
                    false
                } else {
                    true
                }
            });
        }
    }

    pub fn living_species_count(&self) -> usize {
        self.species.iter().filter(|s| s.population > 0).count()
    }

    pub fn public_species(&self) -> Vec<SpeciesInfo> {
        let mut out: Vec<SpeciesInfo> = self
            .species
            .iter()
            .filter(|s| s.population > 0 || s.id == 1 || s.peak_population >= 10)
            .map(|s| SpeciesInfo {
                id: s.id,
                name: s.name.clone(),
                parent: s.parent,
                population: s.population,
                first_seen: s.first_seen,
                traits: s.traits.clone(),
            })
            .collect();
        out.sort_by(|a, b| b.population.cmp(&a.population).then(a.id.cmp(&b.id)));
        out
    }
}

pub fn traits_from_genome(g: &Genome, max_segments: usize) -> SpeciesTraits {
    let plan = g.develop(max_segments);
    let n = plan.len().max(1) as f32;
    let mut t = SpeciesTraits {
        segments: n,
        hue: g.hue,
        ..SpeciesTraits::default()
    };
    for s in &plan {
        t.radius += s.radius;
        match s.kind {
            SegmentKind::Body => {}
            SegmentKind::Leaf => t.leaf += 1.0,
            SegmentKind::Mouth => t.mouth += 1.0,
            SegmentKind::Spike => t.spike += 1.0,
            SegmentKind::Tail => t.tail += 1.0,
            SegmentKind::Eye => t.eye += 1.0,
            SegmentKind::Shell => t.shell += 1.0,
            SegmentKind::Store => t.store += 1.0,
        }
    }
    t.radius /= n;
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn species_names_are_short_pronounceable_and_stable() {
        let n1 = generate_species_name(123, 1, &[]);
        let n2 = generate_species_name(123, 1, &[]);
        assert_eq!(n1, n2);
        assert!(n1.len() >= 4 && n1.len() <= 10, "name={n1}");
        assert!(n1.chars().next().unwrap().is_ascii_uppercase());
    }
}
