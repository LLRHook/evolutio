//! Headless evolutionary observer for tuning and verification.
//!
//! Usage:
//!   cargo run -p vita --release --example observe -- --seed 1 --steps 200000
//!   cargo run -p vita --release --example observe -- --seed 1 --steps 200000 --control neutral
//!   cargo run -p vita --release --example observe -- --seed 1 --steps 200000 --control no-mutation

use std::env;
use std::fs;
use std::time::Instant;

use vita::{Laws, World};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlMode {
    None,
    Neutral,
    NoMutation,
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut seed: u64 = 1;
    let mut steps: u64 = 200_000;
    let mut every: Option<u64> = None;
    let mut laws_path: Option<String> = None;
    let mut control = ControlMode::None;
    let mut summary_only = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--seed" if i + 1 < args.len() => {
                seed = args[i + 1].parse().unwrap_or(1);
                i += 2;
            }
            "--steps" if i + 1 < args.len() => {
                steps = args[i + 1].parse().unwrap_or(200_000);
                i += 2;
            }
            "--every" if i + 1 < args.len() => {
                every = args[i + 1].parse().ok();
                i += 2;
            }
            "--laws" if i + 1 < args.len() => {
                laws_path = Some(args[i + 1].clone());
                i += 2;
            }
            "--control" if i + 1 < args.len() => {
                control = match args[i + 1].as_str() {
                    "neutral" => ControlMode::Neutral,
                    "no-mutation" => ControlMode::NoMutation,
                    _ => ControlMode::None,
                };
                i += 2;
            }
            "--summary" => {
                summary_only = true;
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }

    let mut laws = match laws_path {
        Some(ref p) => {
            let text = fs::read_to_string(p).expect("read laws file");
            Laws::from_json_lenient(&text)
        }
        None => Laws::default(),
    };

    if control == ControlMode::NoMutation {
        laws.mutation_rate = 0.0;
        laws.structural_mutation_rate = 0.0;
    }

    let mut world = World::new(seed, laws);
    if control == ControlMode::Neutral {
        world.set_neutral_control(true);
    }

    let interval = every.unwrap_or_else(|| (steps / 10).max(1_000));
    let t0 = Instant::now();

    let mut min_pop = usize::MAX;
    let mut max_pop = 0_usize;
    let mut pop_samples = 0_usize;
    let mut pop_sum = 0_usize;
    let mut max_species = 0_usize;

    if !summary_only {
        println!(
            "vita observe | seed={seed} steps={steps} control={}",
            match control {
                ControlMode::None => "selection",
                ControlMode::Neutral => "neutral",
                ControlMode::NoMutation => "no-mutation",
            }
        );
        println!(
            "{:>7} | {:>4} {:>3} {:>5} {:>4} {:>4} {:>5} | {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} | {:>6} {:>6} {:>5}",
            "step",
            "pop",
            "sp",
            "gen",
            "segs",
            "rad",
            "spd",
            "leaf",
            "mth",
            "tail",
            "eye",
            "spk",
            "shl",
            "str",
            "births",
            "deaths",
            "kills"
        );
        println!("{}", "-".repeat(104));
    }

    let mut done = 0_u64;
    let sample_chunk = 2_000_u64.min(interval).max(1);
    while done < steps {
        let next_report = ((done / interval) + 1) * interval;
        let target = next_report.min(steps);
        while done < target {
            let chunk = (target - done).min(sample_chunk) as u32;
            world.step(chunk);
            done += chunk as u64;
            // Track post-establishment population range (after step 10,000)
            if done >= 10_000 || steps < 10_000 {
                let p = world.creatures.len();
                min_pop = min_pop.min(p);
                max_pop = max_pop.max(p);
                pop_sum += p;
                pop_samples += 1;
                max_species = max_species.max(world.ecology.living_species_count());
            }
            // Drain events so queue doesn't churn
            let _ = world.drain_events();
        }
        if !summary_only {
            let s = world.stats();
            println!(
                "{:>7} | {:>4} {:>3} {:>5.1} {:>4.2} {:>4.1} {:>5.2} | {:>3.0}% {:>3.0}% {:>3.0}% {:>3.0}% {:>3.0}% {:>3.0}% {:>3.0}% | {:>6} {:>6} {:>5}",
                s.step,
                s.population,
                s.living_species,
                s.mean_generation,
                s.mean_segments,
                s.mean_radius,
                s.mean_speed,
                s.leaf_frac * 100.0,
                s.mouth_frac * 100.0,
                s.tail_frac * 100.0,
                s.eye_frac * 100.0,
                s.spike_frac * 100.0,
                s.shell_frac * 100.0,
                s.store_frac * 100.0,
                s.total_births,
                s.total_deaths,
                s.total_kills
            );
        }
    }

    let elapsed = t0.elapsed().as_secs_f64();
    let ms_per_step = (elapsed * 1000.0) / (steps.max(1) as f64);
    let s = world.stats();
    let m = &world.ecology.milestones;
    let avg_pop = if pop_samples > 0 {
        pop_sum as f64 / pop_samples as f64
    } else {
        s.population as f64
    };
    if min_pop == usize::MAX {
        min_pop = s.population;
    }

    if summary_only {
        let mut active_organs = 0_u32;
        if s.mouth_frac > 0.0 {
            active_organs += 1;
        }
        if s.tail_frac > 0.0 {
            active_organs += 1;
        }
        if s.eye_frac > 0.0 {
            active_organs += 1;
        }
        if s.spike_frac > 0.0 {
            active_organs += 1;
        }
        println!(
            "seed={seed:>3} alive={} pop={:>4} range={:>3}..{:<4} avg={:>5.1} sp={:>2} (max {:>2}, ever {:>3}) gen={:>5.1} segs={:.2} ge3={:>4.1}% sz={:>4.1}x bond={:.2} spd={:.2} leaf={:>4.1}% mth={:>4.1}% tail={:>4.1}% eye={:>4.1}% spk={:>4.1}% shl={:>4.1}% str={:>4.1}% org={}/4 kills={:>5} first[mth={} tail={} used={} pred={} eye={}] ms/step={:.3}",
            if s.population > 0 { "yes" } else { "NO " },
            s.population,
            min_pop,
            max_pop,
            avg_pop,
            s.living_species,
            max_species,
            s.total_species_ever,
            s.mean_generation,
            s.mean_segments,
            s.frac_ge3_segs * 100.0,
            s.size_span_ratio,
            s.max_bond_ratio,
            s.mean_speed,
            s.leaf_frac * 100.0,
            s.mouth_frac * 100.0,
            s.tail_frac * 100.0,
            s.eye_frac * 100.0,
            s.spike_frac * 100.0,
            s.shell_frac * 100.0,
            s.store_frac * 100.0,
            active_organs,
            s.total_kills,
            fmt_opt(m.first_mouth),
            fmt_opt(m.first_tail),
            fmt_opt(m.first_used_tail),
            fmt_opt(m.first_predator),
            fmt_opt(m.first_eye),
            ms_per_step
        );
        return;
    }

    println!("\nNotable firsts:");
    println!(
        "  division={} leaf={} mouth={} tail={} used_tail={} predator={} eye={} spike={} shell={} store={}",
        fmt_opt(m.first_division),
        fmt_opt(m.first_leaf),
        fmt_opt(m.first_mouth),
        fmt_opt(m.first_tail),
        fmt_opt(m.first_used_tail),
        fmt_opt(m.first_predator),
        fmt_opt(m.first_eye),
        fmt_opt(m.first_spike),
        fmt_opt(m.first_shell),
        fmt_opt(m.first_store)
    );

    println!("\nTop living species:");
    for sp in world
        .species()
        .into_iter()
        .filter(|sp| sp.population > 0)
        .take(8)
    {
        println!(
            "  #{:<3} {:<10} parent=#{:<3} pop={:<3} seen={:<6} segs={:.1} leaf={:.1} mth={:.1} tail={:.1} eye={:.1} spk={:.1} spd={:.2}",
            sp.id,
            sp.name,
            sp.parent,
            sp.population,
            sp.first_seen,
            sp.traits.segments,
            sp.traits.leaf,
            sp.traits.mouth,
            sp.traits.tail,
            sp.traits.eye,
            sp.traits.spike,
            sp.traits.speed
        );
    }

    println!(
        "\nSummary: pop={} (range {}..{}, avg {:.1}), species={} (ever {}), ge3={:.1}%, size_ratio={:.1}x, max_bond={:.2}, hash={:#018x}, {:.2}s ({:.3} ms/step)",
        s.population,
        min_pop,
        max_pop,
        avg_pop,
        s.living_species,
        s.total_species_ever,
        s.frac_ge3_segs * 100.0,
        s.size_span_ratio,
        s.max_bond_ratio,
        world.state_hash(),
        elapsed,
        ms_per_step
    );
}

fn fmt_opt(v: Option<u64>) -> String {
    v.map(|x| x.to_string()).unwrap_or_else(|| "-".to_string())
}
