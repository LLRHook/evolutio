//! Vita: the living evolution simulation.
//!
//! Soft-bodied creatures grown from body and brain genomes in 2D diffusing water,
//! evolving by natural selection with no fitness function. See `docs/VITA.md`.

pub mod fields;
pub mod genome;
pub mod laws;
pub mod math;
pub mod physics;
pub mod snapshot;
pub mod species;
pub mod wasm_api;
pub mod world;

pub use genome::{Genome, SegmentGene, SegmentKind};
pub use laws::Laws;
pub use snapshot::{SNAPSHOT_VERSION, decode_snapshot, encode_snapshot};
pub use species::{Milestones, SimEvent, SpeciesInfo, SpeciesTraits};
pub use world::{CreatureInspection, World, WorldStats};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::genome::BRAIN_OUTPUTS;
    use crate::math::PI;

    #[test]
    fn first_cell_founds_living_world() {
        let mut world = World::new(1, Laws::default());
        assert_eq!(world.creatures.len(), 1);
        assert_eq!(world.creatures[0].segs.len(), 1);
        assert_eq!(world.creatures[0].segs[0].kind, SegmentKind::Body);

        world.step(5_000);
        assert!(
            world.creatures.len() > 5,
            "expected founding colony, got {}",
            world.creatures.len()
        );
        assert!(world.ecology.milestones.first_division.is_some());
    }

    #[test]
    fn swimming_comes_solely_from_water_drag() {
        // Build a 2-segment creature (body + tail) with an oscillating recurrent brain
        let mut g = Genome::first_cell();
        g.segments.push(SegmentGene {
            parent: 0,
            kind: SegmentKind::Tail,
            radius: 5.5,
            angle: PI,
            spacing: 0.85,
            stiffness: 1.0,
            muscle_channel: 0,
            muscle_gain: 1.0,
            mirror: false,
            mirror_phase: 1,
            repeat: 1,
            scale: 0.85,
            bend: 0.0,
            radial: 1,
            repeat_on: false,
        });
        // 2-neuron Hopf oscillator in hidden units 0 and 1 driving output 0
        let h = g.brain.hidden as usize;
        g.brain.leak[0] = 0.35;
        g.brain.leak[1] = 0.35;
        g.brain.w_rec[1] = 2.6;
        g.brain.w_rec[h] = -2.6;
        g.brain.w_rec[0] = 1.1;
        g.brain.w_rec[h + 1] = 1.1;
        g.brain.w_out[0] = 2.5;
        let _ = BRAIN_OUTPUTS;

        // 1) In water (drag > 0), oscillating tail propels creature significantly forward
        let laws_water = Laws {
            temperature: 0.0, // zero thermal jitter (set directly after World::new)
            base_upkeep: 0.0005,
            repro_cooldown: 4000,
            ..Laws::default()
        };
        let mut w_water = World::new(9, Laws::default());
        w_water.laws = laws_water.clone();
        w_water.creatures.clear();
        let mut c_swim = world::Creature::from_genome(
            10,
            1,
            0,
            g.clone(),
            700.0,
            450.0,
            0.0,
            1.0,
            Some(50.0),
            &laws_water,
        );
        c_swim.hidden[0] = 0.6;
        w_water.creatures.push(c_swim);
        let start_x = w_water.creatures[0].cx;
        w_water.step(400);
        let swim_dx = w_water.creatures[0].cx - start_x;

        // 2) Same creature with zero muscle strength (non-flapping tail) does not swim
        let mut laws_still = laws_water.clone();
        laws_still.muscle_strength = 0.0;
        let mut w_still = World::new(9, Laws::default());
        w_still.laws = laws_still.clone();
        w_still.creatures.clear();
        let mut c_still = world::Creature::from_genome(
            10,
            1,
            0,
            g.clone(),
            700.0,
            450.0,
            0.0,
            1.0,
            Some(50.0),
            &laws_still,
        );
        c_still.hidden[0] = 0.6;
        w_still.creatures.push(c_still);
        w_still.step(400);
        let still_dx = w_still.creatures[0].cx - start_x;

        assert!(
            swim_dx > 30.0,
            "expected physical tail propulsion > 30 units, got {swim_dx:.2}"
        );
        assert!(
            still_dx.abs() < 1e-2,
            "non-flapping creature should stay near start, moved {still_dx:.4}"
        );

        // 3) Momentum conservation check: with water_drag = 0.0 (vacuum), internal muscle
        //    torques cannot displace the center of mass!
        let mut laws_vac = laws_water;
        laws_vac.water_drag = 0.0; // bypass clamp directly to test pure internal physics
        laws_vac.muscle_strength = 0.6; // keep internal velocities below the safety speed cap
        let mut w_vac = World::new(9, Laws::default());
        w_vac.laws = laws_vac.clone();
        w_vac.creatures.clear();
        let mut c_vac = world::Creature::from_genome(
            10,
            1,
            0,
            g,
            700.0,
            450.0,
            0.0,
            1.0,
            Some(50.0),
            &laws_vac,
        );
        c_vac.hidden[0] = 0.6;
        let vac_start_x = c_vac.cx;
        let vac_start_y = c_vac.cy;
        w_vac.creatures.push(c_vac);
        w_vac.step(200);
        let vac_dx = (w_vac.creatures[0].cx - vac_start_x).abs();
        let vac_dy = (w_vac.creatures[0].cy - vac_start_y).abs();
        assert!(
            vac_dx < 1e-2 && vac_dy < 1e-2,
            "vacuum internal forces must conserve COM: dx={vac_dx}, dy={vac_dy}"
        );
    }

    #[test]
    fn a_tapered_tail_keeps_its_shape_and_future_after_loading() {
        let mut original = World::new(7, Laws::default());
        let mut worm = Genome::first_cell();
        worm.segments[0].radius = 3.2;
        worm.segments[0].repeat = 5;
        worm.segments[0].scale = 0.7;
        let body = serde_json::to_string(&worm).unwrap();
        let index = original.spawn_json(&body, 620.0, 450.0);
        assert!(index >= 0);
        original.step(12);
        let tail = &original.creatures[index as usize].segs;
        assert!(tail.iter().any(|segment| segment.base_radius < 2.0));

        let snapshot = encode_snapshot(&original);
        let mut restored = decode_snapshot(&snapshot, None).unwrap();
        let copied = &restored.creatures[index as usize].segs;
        for (before, after) in tail.iter().zip(copied) {
            assert_eq!(before.base_radius, after.base_radius);
        }
        assert!(encode_snapshot(&restored) == snapshot);
        original.step(240);
        restored.step(240);
        assert_eq!(original.state_hash(), restored.state_hash());
    }

    #[test]
    fn deterministic_repeat_and_exact_snapshot_restore() {
        let mut a = World::new(42, Laws::default());
        let mut b = World::new(42, Laws::default());
        a.step(2_500);
        b.step(2_500);
        assert_eq!(a.state_hash(), b.state_hash());

        let snap = encode_snapshot(&a);
        let mut restored = decode_snapshot(&snap, None).expect("valid snapshot");
        assert_eq!(a.state_hash(), restored.state_hash());

        a.step(1_500);
        restored.step(1_500);
        assert_eq!(
            a.state_hash(),
            restored.state_hash(),
            "restored world must produce exact same future"
        );
    }

    #[test]
    fn hostile_inputs_never_panic() {
        let mut w = World::new(1, Laws::default());
        w.step(100);
        assert!(!w.kill(999_999));
        assert!(!w.push(999_999, f32::NAN, f32::INFINITY));
        assert!(w.inspect(999_999).is_none());
        assert_eq!(w.pick(f32::NAN, f32::INFINITY), -1);
        w.feed(f32::NAN, -500.0, f32::INFINITY);
        w.stir(f32::INFINITY, f32::NAN, f32::NAN, f32::INFINITY);
        assert_eq!(w.spawn_json("{broken json", f32::NAN, f32::INFINITY), -1);
        w.patch_laws_json(r#"{"world_width": -100, "water_drag": "bad", "dt": 9999}"#);

        // Truncated & corrupted snapshots must return None cleanly
        let snap = encode_snapshot(&w);
        assert!(decode_snapshot(&[], None).is_none());
        assert!(decode_snapshot(b"VITA", None).is_none());
        assert!(decode_snapshot(&snap[..snap.len() / 2], None).is_none());
        let mut bad = snap.clone();
        bad[10] ^= 0xFF;
        assert!(decode_snapshot(&bad, None).is_none());
    }

    #[test]
    fn live_laws_patch_clamps_and_keeps_world_running() {
        let mut w = World::new(3, Laws::default());
        w.step(800);
        w.patch_laws_json(
            r#"{"world_width": 600, "world_height": 500, "light_intensity": 1.6, "unknown_future_key": 42}"#,
        );
        assert_eq!(w.laws.world_width, 600.0);
        assert_eq!(w.laws.world_height, 500.0);
        assert_eq!(w.laws.light_intensity, 1.6);
        w.step(400);
        assert!(w.creatures.iter().all(|c| c.cx >= 0.0 && c.cx <= 600.0));
        assert!(w.creatures.iter().all(|c| c.cy >= 0.0 && c.cy <= 500.0));
    }

    #[test]
    fn predation_and_shell_armor_work() {
        let laws = Laws::default();
        let mut g_pred = Genome::first_cell();
        g_pred.segments[0].kind = SegmentKind::Mouth;
        g_pred.segments[0].radius = 8.0;

        let mut g_soft = Genome::first_cell();
        g_soft.segments[0].radius = 7.0;

        let mut g_armored = Genome::first_cell();
        g_armored.segments[0].kind = SegmentKind::Shell;
        g_armored.segments[0].radius = 7.0;

        let run_fight = |victim_genome: Genome| {
            let mut w = World::new(11, laws.clone());
            w.creatures.clear();
            let mut pred = world::Creature::from_genome(
                10,
                1,
                0,
                g_pred.clone(),
                700.0,
                450.0,
                0.0,
                1.0,
                Some(20.0),
                &laws,
            );
            pred.age = 200;
            let mut prey = world::Creature::from_genome(
                11,
                2,
                0,
                victim_genome,
                711.0,
                450.0,
                PI,
                1.0,
                Some(25.0),
                &laws,
            );
            prey.age = 200;
            w.creatures.push(pred);
            w.creatures.push(prey);
            w.step(15);
            let prey_e = w
                .creatures
                .iter()
                .find(|c| c.id == 11)
                .map(|c| c.energy)
                .unwrap_or(0.0);
            (prey_e, w.total_kills)
        };

        let (soft_e, _) = run_fight(g_soft);
        let (armored_e, _) = run_fight(g_armored);
        assert!(
            armored_e > soft_e + 1.0,
            "shell should reduce mouth damage: armored={armored_e:.2} vs soft={soft_e:.2}"
        );
    }

    #[test]
    fn eyes_sense_creatures_ahead_only() {
        let laws = Laws::default();
        let mut g_eye = Genome::first_cell();
        g_eye.segments[0].kind = SegmentKind::Eye;
        let g_target = Genome::first_cell();

        let mut w = World::new(13, laws.clone());
        w.creatures.clear();
        let observer =
            world::Creature::from_genome(1, 1, 0, g_eye, 700.0, 450.0, 0.0, 1.0, Some(20.0), &laws);
        let ahead = world::Creature::from_genome(
            2,
            2,
            0,
            g_target.clone(),
            760.0,
            450.0,
            0.0,
            1.0,
            Some(20.0),
            &laws,
        );
        w.creatures.push(observer.clone());
        w.creatures.push(ahead);
        w.scratch.build_eye_grid(&w.creatures, &w.laws);
        let (prey_ahead, _, _) = physics::sense_eyes(0, &w.creatures, &w.scratch, &w.laws);
        assert!(
            prey_ahead > 0.3,
            "expected eye signal ahead, got {prey_ahead}"
        );

        // Place target behind observer
        w.creatures[1].cx = 640.0;
        w.scratch.build_eye_grid(&w.creatures, &w.laws);
        let (prey_behind, _, _) = physics::sense_eyes(0, &w.creatures, &w.scratch, &w.laws);
        assert_eq!(prey_behind, 0.0, "eye should not see behind");
    }

    #[test]
    fn wasm_abi_hostile_calls_never_panic() {
        use crate::wasm_api::*;
        // Invalid handles & null pointers
        vita_step(0, 100);
        vita_step(9999, 100);
        assert_eq!(vita_time(9999), 0.0);
        assert_eq!(vita_kill(0, -1), 0);
        assert_eq!(vita_kill(9999, 0), 0);
        assert_eq!(vita_push(9999, 0, f32::NAN, f32::INFINITY), 0);
        assert_eq!(vita_pick(9999, f32::NAN, 0.0), -1);
        assert_eq!(vita_inspect(9999, -5), 0);
        assert_eq!(vita_species(9999), 0);
        assert_eq!(vita_events(9999), 0);
        assert_eq!(vita_snapshot(9999), 0);
        assert_eq!(
            unsafe { vita_restore(core::ptr::null(), 0, core::ptr::null(), 0) },
            0
        );
        let garbage = [1_u8, 2, 3, 4, 5];
        assert_eq!(
            unsafe { vita_restore(garbage.as_ptr(), garbage.len() as u32, core::ptr::null(), 0) },
            0
        );

        let h = unsafe { vita_create(7, 0, core::ptr::null(), 0) };
        assert!(h > 0);
        vita_step(h, 50);
        assert_eq!(vita_time(h), 50.0);
        vita_destroy(h);
        // Double destroy is safe
        vita_destroy(h);
    }

    #[test]
    fn bonds_never_stretch_in_collisions_and_segments_export_ten_floats() {
        let laws = Laws::default();
        let mut w = World::new(7, laws.clone());
        // Spawn a multi-segment worm and slam another creature into it at high speed
        let mut worm = Genome::first_cell();
        worm.segments[0].repeat = 6;
        worm.segments[0].scale = 0.85;
        worm.segments.push(SegmentGene {
            parent: 0,
            kind: SegmentKind::Leaf,
            radius: 4.5,
            angle: 1.3,
            spacing: 0.78,
            stiffness: 1.0,
            muscle_channel: 0,
            muscle_gain: 0.8,
            mirror: true,
            mirror_phase: -1,
            repeat: 1,
            scale: 0.85,
            bend: 0.0,
            radial: 1,
            repeat_on: true,
        });
        let j = serde_json::to_string(&worm).unwrap();
        let idx_a = w.spawn_json(&j, 700.0, 450.0) as usize;
        let idx_b = w.spawn_json(&j, 725.0, 450.0) as usize;
        w.push(idx_a, 18.0, 4.0);
        w.push(idx_b, -18.0, -4.0);

        let mut worst_ratio = 0.0_f32;
        for _ in 0..300 {
            w.step(1);
            let st = w.stats();
            worst_ratio = worst_ratio.max(st.max_bond_ratio);
        }
        assert!(
            worst_ratio < 1.25,
            "expected max bond ratio < 1.25 in high-speed collisions, got {worst_ratio:.3}"
        );

        // Verify 10-float segment export layout: [x,y,r,ang,kind,hue,energy,ci,parent,flex]
        assert_eq!(w.exports.segments.len() % 10, 0);
        let n_seg = w.exports.segments.len() / 10;
        for s in 0..n_seg {
            let base = s * 10;
            let ci = w.exports.segments[base + 7] as usize;
            let parent = w.exports.segments[base + 8] as i32;
            let flex = w.exports.segments[base + 9];
            assert!((-1.0..=1.0).contains(&flex), "flex out of range: {flex}");
            if parent >= 0 {
                let p_idx = parent as usize;
                assert!(p_idx < n_seg, "parent index out of bounds: {p_idx}/{n_seg}");
                assert_eq!(
                    w.exports.segments[p_idx * 10 + 7] as usize,
                    ci,
                    "parent segment must belong to same creature"
                );
            } else {
                assert_eq!(parent, -1);
            }
        }
    }

    #[test]
    fn spawn_json_and_snapshot_restore_never_keep_four_arm_radial() {
        let mut w = World::new(11, Laws::default());
        let mut g4 = genome::Genome::first_cell();
        g4.segments.push(genome::SegmentGene {
            parent: 0,
            kind: genome::SegmentKind::Leaf,
            radius: 5.0,
            angle: 0.0,
            spacing: 0.8,
            stiffness: 1.0,
            muscle_channel: 0,
            muscle_gain: 0.6,
            mirror: false,
            mirror_phase: 1,
            repeat: 2,
            scale: 0.85,
            bend: 0.35,
            radial: 4,
            repeat_on: false,
        });
        let json = serde_json::to_string(&g4).unwrap();
        let raw_idx = w.spawn_json(&json, 500.0, 450.0);
        assert!(raw_idx >= 0, "spawn ok");
        let idx = raw_idx as usize;
        assert_eq!(w.creatures[idx].genome.segments[1].radial, 5);
        assert_eq!(w.creatures[idx].segs.len(), 1 + 5 * 2);

        // Force BOTH radial = 4 in genome AND 4 child arms in segs (simulating a legacy v2 snapshot
        // actually built with 4 arms, so turning off the snapshot repair immediately fails this test).
        w.creatures[idx].genome.segments[1].radial = 4;
        w.creatures[idx].segs.truncate(1 + 4 * 2);
        let before_arms: usize = w.creatures[idx]
            .segs
            .iter()
            .filter(|s| s.parent == 0)
            .count();
        assert_eq!(before_arms, 4, "pre-condition: legacy snapshot has 4 arms");
        let bytes = encode_snapshot(&w);
        let restored = decode_snapshot(&bytes, None).expect("restore ok");
        assert_eq!(restored.creatures[idx].genome.segments[1].radial, 5);
        let arms: usize = restored.creatures[idx]
            .segs
            .iter()
            .filter(|s| s.parent == 0)
            .count();
        assert_eq!(arms, 5, "snapshot restore must repair radial=4 to 5 arms");
        assert_eq!(restored.creatures[idx].segs.len(), 1 + 5 * 2);
    }

    #[test]
    fn snapshot_roundtrips_past_512_living_species() {
        let laws = Laws {
            mutation_rate: 0.5,
            species_threshold: 0.25,
            light_intensity: 1.5,
            ..Laws::default()
        };
        let mut w = World::new(7, laws);
        // Spawn 600 distinct-species creatures so living species exceed 512.
        for i in 0..600_u32 {
            let mut g = genome::Genome::first_cell();
            g.hue = (i as f32 * 0.013) % 1.0;
            g.segments[0].radius = 5.0 + (i % 11) as f32 * 0.6;
            g.brain.bias[0] = ((i % 40) as f32 - 20.0) * 0.1;
            let json = serde_json::to_string(&g).unwrap();
            let x = 80.0 + ((i * 53) % 1240) as f32;
            let y = 80.0 + ((i * 37) % 740) as f32;
            let idx = w.spawn_json(&json, x, y);
            assert!(idx >= 0);
            w.creatures[idx as usize].species = 100 + i;
            w.ecology.species.push(species::SpeciesRecord {
                id: 100 + i,
                name: format!("Sp{i}"),
                parent: 1,
                first_seen: 1,
                extinct_at: None,
                population: 1,
                peak_population: 1,
                traits: species::SpeciesTraits::default(),
                founder: g,
            });
        }
        assert!(w.ecology.species.len() > 512);
        let bytes = encode_snapshot(&w);
        let restored = decode_snapshot(&bytes, None).expect("must read snapshot with >512 species");
        assert_eq!(restored.creatures.len(), w.creatures.len());
        assert_eq!(restored.ecology.species.len(), w.ecology.species.len());
    }

    #[test]
    fn restore_with_identical_laws_patch_is_bit_exact() {
        let mut w1 = World::new(23, Laws::default());
        w1.step(600);
        let snap = encode_snapshot(&w1);
        let same_laws = w1.laws.to_json();
        let mut w2 = decode_snapshot(&snap, Some(&same_laws)).expect("restore ok");
        w1.step(1200);
        w2.step(1200);
        assert_eq!(
            w1.state_hash(),
            w2.state_hash(),
            "restoring with identical laws must resume bit-for-bit identically"
        );
    }
}
