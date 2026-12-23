//! Render an SVG contact sheet of living evolved creatures in Rheinberg illumination,
//! using filled tapered capsules between each segment and its parent (no thin rods).
//!
//! Usage:
//!   cargo run -p vita --release --example contact_sheet -- --seed 1 --steps 100000 --out sheet.svg

use std::env;
use std::fmt::Write as _;
use std::fs;

use vita::math::{PI, atan2_f32, cos_f32, sin_f32};
use vita::{Laws, SegmentKind, World};

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut seed: u64 = 1;
    let mut steps: u64 = 100_000;
    let mut out_path = String::from("contact_sheet.svg");
    let mut count: usize = 24;
    let mut laws_path: Option<String> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--seed" if i + 1 < args.len() => {
                seed = args[i + 1].parse().unwrap_or(1);
                i += 2;
            }
            "--steps" if i + 1 < args.len() => {
                steps = args[i + 1].parse().unwrap_or(100_000);
                i += 2;
            }
            "--out" if i + 1 < args.len() => {
                out_path = args[i + 1].clone();
                i += 2;
            }
            "--count" if i + 1 < args.len() => {
                count = args[i + 1].parse().unwrap_or(24).clamp(1, 48);
                i += 2;
            }
            "--laws" if i + 1 < args.len() => {
                laws_path = Some(args[i + 1].clone());
                i += 2;
            }
            _ => i += 1,
        }
    }

    let laws = match laws_path {
        Some(ref p) => {
            let text = fs::read_to_string(p).expect("read laws file");
            Laws::from_json_lenient(&text)
        }
        None => Laws::default(),
    };

    let mut world = World::new(seed, laws);
    let mut done = 0_u64;
    while done < steps {
        let chunk = (steps - done).min(5_000) as u32;
        world.step(chunk);
        done += chunk as u64;
        let _ = world.drain_events();
    }
    world.refresh_species_stats(world.time);

    // Pick diverse living creatures via round-robin across species, mixing large and small
    // mature morphs so both giants and quick small forms are visible side by side.
    let mut order: Vec<usize> = (0..world.creatures.len()).collect();
    order.sort_by(|&a, &b| {
        let ca = &world.creatures[a];
        let cb = &world.creatures[b];
        let adult_a = u8::from(ca.growth >= 0.88);
        let adult_b = u8::from(cb.growth >= 0.88);
        adult_b
            .cmp(&adult_a)
            .then(cb.segs.len().cmp(&ca.segs.len()))
            .then(cb.age.cmp(&ca.age))
    });

    let mut groups: Vec<(u32, Vec<usize>)> = Vec::new();
    for &idx in &order {
        let sp = world.creatures[idx].species;
        if let Some(g) = groups.iter_mut().find(|(id, _)| *id == sp) {
            g.1.push(idx);
        } else {
            groups.push((sp, vec![idx]));
        }
    }
    // Sort clades by descending standing biomass (area sum) so both abundant nimble small
    // clades and lower-headcount giant K-strategist clades appear truthfully side by side.
    let clade_biomass = |members: &[usize]| -> f32 {
        members
            .iter()
            .map(|&idx| {
                world.creatures[idx]
                    .segs
                    .iter()
                    .map(|s| s.radius * s.radius)
                    .sum::<f32>()
            })
            .sum()
    };
    groups.sort_by(|a, b| {
        clade_biomass(&b.1)
            .partial_cmp(&clade_biomass(&a.1))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });

    let mut chosen: Vec<usize> = Vec::new();
    let mut round = 0_usize;
    while chosen.len() < count {
        let mut added = false;
        for (_, members) in &groups {
            if chosen.len() >= count {
                break;
            }
            if round < members.len() {
                chosen.push(members[round]);
                added = true;
            }
        }
        if !added {
            break;
        }
        round += 1;
    }

    let svg = render_svg(&world, &chosen, seed, steps);
    fs::write(&out_path, svg).expect("write svg contact sheet");
    let st = world.stats();
    println!(
        "Wrote {} ({} specimens from pop={}, species={}, segs={:.2}, ge3={:.1}%, size={:.1}x, max_bond={:.2})",
        out_path,
        chosen.len(),
        st.population,
        st.living_species,
        st.mean_segments,
        st.frac_ge3_segs * 100.0,
        st.size_span_ratio,
        st.max_bond_ratio
    );
}

#[derive(Clone, Copy)]
struct LocalSeg {
    x: f32,
    y: f32,
    r: f32,
    ang: f32,
    parent: i16,
    kind: SegmentKind,
    hue: f32,
}

fn render_svg(world: &World, chosen: &[usize], seed: u64, steps: u64) -> String {
    let cols = 6_usize;
    let rows = chosen.len().div_ceil(cols).max(1);
    let cell_w = 220.0_f32;
    let cell_h = 228.0_f32;
    let pad_x = 36.0_f32;
    let header_h = 84.0_f32;
    let footer_h = 46.0_f32;
    let width = pad_x * 2.0 + cols as f32 * cell_w;
    let height = header_h + rows as f32 * cell_h + footer_h;

    let st = world.stats();
    let mut svg = String::with_capacity(128 * 1024);

    let _ = writeln!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:.0} {height:.0}" width="{width:.0}" height="{height:.0}">"##
    );
    let _ = writeln!(
        svg,
        r##"<defs>
  <radialGradient id="field" cx="50%" cy="46%" r="68%">
    <stop offset="0%" stop-color="#6E1640"/>
    <stop offset="56%" stop-color="#5B1033"/>
    <stop offset="100%" stop-color="#33061B"/>
  </radialGradient>
  <radialGradient id="dish" cx="45%" cy="40%" r="58%">
    <stop offset="0%" stop-color="#7B1D4A" stop-opacity="0.34"/>
    <stop offset="72%" stop-color="#4A0A28" stop-opacity="0.22"/>
    <stop offset="100%" stop-color="#290415" stop-opacity="0.45"/>
  </radialGradient>
  <radialGradient id="bodyShade" cx="38%" cy="32%" r="68%">
    <stop offset="0%" stop-color="#9A3B6A" stop-opacity="0.82"/>
    <stop offset="68%" stop-color="#741E48" stop-opacity="0.90"/>
    <stop offset="100%" stop-color="#C8F6E2" stop-opacity="0.95"/>
  </radialGradient>
  <radialGradient id="leafShade" cx="38%" cy="32%" r="68%">
    <stop offset="0%" stop-color="#62B592" stop-opacity="0.88"/>
    <stop offset="70%" stop-color="#357A60" stop-opacity="0.92"/>
    <stop offset="100%" stop-color="#C8FCE5" stop-opacity="0.96"/>
  </radialGradient>
  <radialGradient id="mouthShade" cx="42%" cy="38%" r="66%">
    <stop offset="0%" stop-color="#2D0719" stop-opacity="0.96"/>
    <stop offset="64%" stop-color="#4A0F2C" stop-opacity="0.92"/>
    <stop offset="100%" stop-color="#F7D4BC" stop-opacity="0.96"/>
  </radialGradient>
  <radialGradient id="shellShade" cx="38%" cy="32%" r="68%">
    <stop offset="0%" stop-color="#78B4A0" stop-opacity="0.85"/>
    <stop offset="66%" stop-color="#48776A" stop-opacity="0.92"/>
    <stop offset="100%" stop-color="#E6FFF4" stop-opacity="0.98"/>
  </radialGradient>
  <radialGradient id="storeShade" cx="40%" cy="36%" r="66%">
    <stop offset="0%" stop-color="#E7C27B" stop-opacity="0.88"/>
    <stop offset="70%" stop-color="#99643C" stop-opacity="0.90"/>
    <stop offset="100%" stop-color="#FFF0C8" stop-opacity="0.96"/>
  </radialGradient>
  <filter id="rimHalo" x="-30%" y="-30%" width="160%" height="160%">
    <feGaussianBlur stdDeviation="2.6" result="blur"/>
    <feMerge>
      <feMergeNode in="blur"/>
      <feMergeNode in="SourceGraphic"/>
    </feMerge>
  </filter>
</defs>
<rect width="100%" height="100%" fill="url(#field)"/>"##
    );

    // Subtle floating microscopic background dust specks
    let mut dust_h = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x517C_C1B7_2722_0A95;
    for _ in 0..95 {
        dust_h ^= dust_h >> 30;
        dust_h = dust_h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let dx = ((dust_h & 0xFFFF) as f32 / 65535.0) * width;
        let dy = (((dust_h >> 16) & 0xFFFF) as f32 / 65535.0) * height;
        let dr = 0.8 + (((dust_h >> 32) & 0xFF) as f32 / 255.0) * 1.8;
        let op = 0.06 + (((dust_h >> 40) & 0xFF) as f32 / 255.0) * 0.14;
        let _ = writeln!(
            svg,
            r##"<circle cx="{dx:.1}" cy="{dy:.1}" r="{dr:.1}" fill="#B9F3DA" fill-opacity="{op:.2}"/>"##
        );
    }

    // Header
    let _ = writeln!(
        svg,
        r##"<text x="{pad_x}" y="40" fill="#B9F3DA" font-family="Familjen Grotesk, Inter, system-ui, sans-serif" font-size="22" font-weight="500">Vita specimen sheet — seed {seed}, step {steps}</text>
<text x="{pad_x}" y="64" fill="#B9F3DA" fill-opacity="0.80" font-family="Familjen Grotesk, Inter, system-ui, sans-serif" font-size="13">Population {pop} · Living species {sp} (ever {ever}) · Mean segments {segs:.2} ({ge3:.0}% ≥3) · Size range {sz:.1}x · Max bond {bond:.2} · Kills {kills}</text>"##,
        pop = st.population,
        sp = st.living_species,
        ever = st.total_species_ever,
        segs = st.mean_segments,
        ge3 = st.frac_ge3_segs * 100.0,
        sz = st.size_span_ratio,
        bond = st.max_bond_ratio,
        kills = st.total_kills
    );

    // Compute a shared reference scale so relative creature sizes are partly preserved,
    // while still keeping tiny organisms legible and giant worms inside their dish.
    let mut world_spans: Vec<f32> = Vec::with_capacity(chosen.len());
    for &ci in chosen {
        let c = &world.creatures[ci];
        let mut x0 = f32::MAX;
        let mut x1 = f32::MIN;
        let mut y0 = f32::MAX;
        let mut y1 = f32::MIN;
        for s in &c.segs {
            x0 = x0.min(s.x - s.radius);
            x1 = x1.max(s.x + s.radius);
            y0 = y0.min(s.y - s.radius);
            y1 = y1.max(s.y + s.radius);
        }
        world_spans.push((x1 - x0).max(y1 - y0).max(12.0));
    }
    let max_world_span = world_spans
        .iter()
        .copied()
        .fold(40.0_f32, f32::max)
        .min(180.0);

    for (slot, &ci) in chosen.iter().enumerate() {
        let col = slot % cols;
        let row = slot / cols;
        let cx = pad_x + (col as f32 + 0.5) * cell_w;
        let cy = header_h + (row as f32 + 0.45) * cell_h;
        let dish_r = 84.0_f32;

        let _ = writeln!(
            svg,
            r##"<circle cx="{cx:.1}" cy="{cy:.1}" r="{dish_r:.1}" fill="url(#dish)" stroke="#B9F3DA" stroke-opacity="0.14" stroke-width="1"/>"##
        );

        let c = &world.creatures[ci];
        let sp_name = world.ecology.species_name(c.species);

        // Rotate so root faces right (+x)
        let root_ang = c.segs[0].angle;
        let cos_r = cos_f32(-root_ang);
        let sin_r = sin_f32(-root_ang);

        let mut pts: Vec<LocalSeg> = Vec::with_capacity(c.segs.len());
        let mut min_x = f32::MAX;
        let mut max_x = f32::MIN;
        let mut min_y = f32::MAX;
        let mut max_y = f32::MIN;

        for s in &c.segs {
            let dx = s.x - c.cx;
            let dy = s.y - c.cy;
            let lx = dx * cos_r - dy * sin_r;
            let ly = dx * sin_r + dy * cos_r;
            let lang = s.angle - root_ang;
            min_x = min_x.min(lx - s.radius * 1.15);
            max_x = max_x.max(lx + s.radius * 1.15);
            min_y = min_y.min(ly - s.radius * 1.15);
            max_y = max_y.max(ly + s.radius * 1.15);
            let hue = (c.genome.hue + s.hue_offset).rem_euclid(1.0);
            pts.push(LocalSeg {
                x: lx,
                y: ly,
                r: s.radius,
                ang: lang,
                parent: s.parent,
                kind: s.kind,
                hue,
            });
        }

        let span = (max_x - min_x).max(max_y - min_y).max(10.0);
        // Gentle compressive scaling: preserves real visual size contrast (giants look huge,
        // tiny swimmers look genuinely small) while keeping every specimen readable inside the dish.
        let fit_scale = (dish_r * 1.56) / span;
        let shared_scale = (dish_r * 1.50) / max_world_span;
        let scale = (fit_scale.min(shared_scale * 1.85)).clamp(0.65, 2.8);
        let mid_x = (min_x + max_x) * 0.5;
        let mid_y = (min_y + max_y) * 0.5;

        let map_pt = |ls: &LocalSeg| -> (f32, f32, f32) {
            (
                cx + (ls.x - mid_x) * scale,
                cy + (ls.y - mid_y) * scale,
                (ls.r * scale).max(2.2),
            )
        };

        // Pass 0: soft translucent backlit outer silhouette halo across the whole organism
        let _ = writeln!(svg, r##"<g filter="url(#rimHalo)" opacity="0.42">"##);
        for (idx, s) in pts.iter().enumerate() {
            let (sx, sy, sr) = map_pt(s);
            if idx > 0 && s.parent >= 0 {
                let p = &pts[(s.parent as usize).min(pts.len() - 1)];
                let (px, py, pr) = map_pt(p);
                let end_r = match s.kind {
                    SegmentKind::Spike => (sr * 0.16).max(0.8),
                    SegmentKind::Tail => (sr * 0.28).max(1.2),
                    _ => sr * 0.96,
                };
                if let Some(d) = tapered_capsule_path(px, py, pr * 0.98, sx, sy, end_r) {
                    let _ = writeln!(svg, r##"  <path d="{d}" fill="#B9F3DA"/>"##);
                }
            }
            if idx == 0 || !matches!(s.kind, SegmentKind::Spike | SegmentKind::Tail) {
                let _ = writeln!(
                    svg,
                    r##"  <circle cx="{sx:.1}" cy="{sy:.1}" r="{:.1}" fill="#B9F3DA"/>"##,
                    sr * 1.04
                );
            }
        }
        let _ = writeln!(svg, "</g>");

        // Pass 1a: outer backlit membrane rim around every capsule & dome (drawn underneath fills
        // so neighboring segments fuse into one continuous organic wet body with no hard seams)
        let _ = writeln!(svg, "<g>");
        for (idx, s) in pts.iter().enumerate() {
            let (sx, sy, sr) = map_pt(s);
            if idx > 0 && s.parent >= 0 {
                let p = &pts[(s.parent as usize).min(pts.len() - 1)];
                let (px, py, pr) = map_pt(p);
                let (ra, rb, rim, sw) = match s.kind {
                    SegmentKind::Spike => (pr * 0.44, (sr * 0.14).max(0.8), "#F2FFF8", 1.8),
                    SegmentKind::Tail => (pr * 0.72, (sr * 0.26).max(1.2), "#C8FBE4", 1.9),
                    SegmentKind::Shell => (pr * 0.92, sr * 0.94, "#E8FFF6", 3.4),
                    SegmentKind::Mouth => (pr * 0.88, sr * 0.92, "#F7D8C4", 2.4),
                    _ => (pr * 0.90, sr * 0.92, "#C9FCE5", 2.3),
                };
                if let Some(d) = tapered_capsule_path(px, py, ra, sx, sy, rb) {
                    let _ = writeln!(
                        svg,
                        r##"  <path d="{d}" fill="none" stroke="{rim}" stroke-opacity="0.88" stroke-width="{sw:.2}" stroke-linejoin="round"/>"##
                    );
                }
            }
            if idx == 0 || !matches!(s.kind, SegmentKind::Spike | SegmentKind::Tail) {
                let (rim, sw) = match s.kind {
                    SegmentKind::Shell => ("#EAFFF6", 3.6),
                    SegmentKind::Mouth => ("#F6D4BE", 2.6),
                    SegmentKind::Eye => ("#DDFCF0", 2.4),
                    _ => ("#C9FCE5", 2.4),
                };
                let _ = writeln!(
                    svg,
                    r##"  <circle cx="{sx:.1}" cy="{sy:.1}" r="{sr:.1}" fill="none" stroke="{rim}" stroke-opacity="0.88" stroke-width="{sw:.2}"/>"##
                );
            }
        }

        // Pass 1b: continuous filled tapered capsules linking every child to its parent (NO thin rods!)
        for s in pts.iter().skip(1) {
            if s.parent < 0 {
                continue;
            }
            let p = &pts[(s.parent as usize).min(pts.len() - 1)];
            let (px, py, pr) = map_pt(p);
            let (sx, sy, sr) = map_pt(s);
            let (ra, rb, fill) = match s.kind {
                SegmentKind::Spike => (pr * 0.44, (sr * 0.14).max(0.8), "#D6F7E8"),
                SegmentKind::Tail => (pr * 0.72, (sr * 0.26).max(1.2), "url(#leafShade)"),
                SegmentKind::Leaf => (pr * 0.90, sr * 0.92, "url(#leafShade)"),
                SegmentKind::Shell => (pr * 0.92, sr * 0.94, "url(#shellShade)"),
                SegmentKind::Store => (pr * 0.88, sr * 0.92, "url(#storeShade)"),
                SegmentKind::Mouth => (pr * 0.86, sr * 0.90, "url(#mouthShade)"),
                _ => (pr * 0.90, sr * 0.92, "url(#bodyShade)"),
            };
            if let Some(d) = tapered_capsule_path(px, py, ra, sx, sy, rb) {
                let _ = writeln!(svg, r##"  <path d="{d}" fill="{fill}"/>"##);
            }
            // Delicate translucent caudal fin blade at the tip of tail segments
            if s.kind == SegmentKind::Tail {
                let dx = sx - px;
                let dy = sy - py;
                let len = (dx * dx + dy * dy).sqrt().max(1.0);
                let ux = dx / len;
                let uy = dy / len;
                let nx = -uy;
                let ny = ux;
                let tip_x = sx + ux * sr * 0.85;
                let tip_y = sy + uy * sr * 0.85;
                let fin_w = sr * 0.62;
                let base_x = sx - ux * sr * 0.35;
                let base_y = sy - uy * sr * 0.35;
                let _ = writeln!(
                    svg,
                    r##"  <path d="M {bx:.1} {by:.1} Q {c1x:.1} {c1y:.1} {tx:.1} {ty:.1} Q {c2x:.1} {c2y:.1} {bx:.1} {by:.1} Z" fill="#9AE8C6" fill-opacity="0.38" stroke="#D2FDE9" stroke-opacity="0.72" stroke-width="0.9"/>"##,
                    bx = base_x,
                    by = base_y,
                    c1x = sx + nx * fin_w,
                    c1y = sy + ny * fin_w,
                    tx = tip_x,
                    ty = tip_y,
                    c2x = sx - nx * fin_w,
                    c2y = sy - ny * fin_w,
                );
            }
        }

        // Pass 2: soft dome interiors, specular highlights, and cytoplasmic organelles
        for pass in 0..2 {
            for (idx, s) in pts.iter().enumerate() {
                let is_top = matches!(s.kind, SegmentKind::Eye | SegmentKind::Mouth);
                if (pass == 0 && is_top) || (pass == 1 && !is_top) {
                    continue;
                }
                let (sx, sy, sr) = map_pt(s);
                draw_segment_dome(
                    &mut svg,
                    sx,
                    sy,
                    sr,
                    s.ang,
                    s.kind,
                    s.hue,
                    c.id ^ (idx as u32),
                    idx == 0,
                );
            }
        }
        let _ = writeln!(svg, "</g>");

        // Specimen caption under dish
        let label_y = cy + dish_r + 18.0;
        let mut kind_tag = String::new();
        let has = |k: SegmentKind| c.segs.iter().any(|s| s.kind == k);
        if has(SegmentKind::Leaf) {
            kind_tag.push('L');
        }
        if has(SegmentKind::Mouth) {
            kind_tag.push('M');
        }
        if has(SegmentKind::Tail) {
            kind_tag.push('T');
        }
        if has(SegmentKind::Eye) {
            kind_tag.push('E');
        }
        if has(SegmentKind::Spike) {
            kind_tag.push('K');
        }
        if has(SegmentKind::Shell) {
            kind_tag.push('S');
        }
        if has(SegmentKind::Store) {
            kind_tag.push('V');
        }
        if kind_tag.is_empty() {
            kind_tag.push('B');
        }
        let _ = writeln!(
            svg,
            r##"<text x="{cx:.1}" y="{label_y:.1}" text-anchor="middle" fill="#B9F3DA" font-family="Familjen Grotesk, Inter, system-ui, sans-serif" font-size="13" font-weight="500">{sp_name}</text>
<text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="#B9F3DA" fill-opacity="0.70" font-family="Familjen Grotesk, Inter, system-ui, sans-serif" font-size="11">{} segs · span {:.0} · gen {} · {}</text>"##,
            label_y + 15.0,
            c.segs.len(),
            world_spans[slot],
            c.generation,
            kind_tag
        );
    }

    let foot_y = height - 16.0;
    let _ = writeln!(
        svg,
        r##"<text x="{pad_x}" y="{foot_y:.1}" fill="#B9F3DA" fill-opacity="0.65" font-family="Familjen Grotesk, Inter, system-ui, sans-serif" font-size="11">Key: B body · L leaf · M mouth · T tail · E eye · K spike · S shell · V store · Tapered capsule bodies in Rheinberg illumination (#5B1033 / #B9F3DA)</text>
</svg>"##
    );
    svg
}

/// Exact geometric SVG path for a filled tapered capsule smoothly tangent to circles (ax,ay,ra) and (bx,by,rb).
fn tapered_capsule_path(ax: f32, ay: f32, ra: f32, bx: f32, by: f32, rb: f32) -> Option<String> {
    let dx = bx - ax;
    let dy = by - ay;
    let d = (dx * dx + dy * dy).sqrt();
    if d < 0.2 {
        return None;
    }
    let ra = ra.max(0.8);
    let rb = rb.max(0.8);
    // If one circle fully contains the other, fall back to the larger circle
    if d <= (ra - rb).abs() + 0.05 {
        let (cx, cy, r) = if ra >= rb { (ax, ay, ra) } else { (bx, by, rb) };
        return Some(format!(
            "M {:.1} {:.1} A {:.1} {:.1} 0 1 0 {:.1} {:.1} A {:.1} {:.1} 0 1 0 {:.1} {:.1} Z",
            cx - r,
            cy,
            r,
            r,
            cx + r,
            cy,
            r,
            r,
            cx - r,
            cy
        ));
    }

    let base_ang = atan2_f32(dy, dx);
    // cos(alpha) = (ra - rb) / d; exact tangent angle offset
    let cos_a = ((ra - rb) / d).clamp(-0.995, 0.995);
    let alpha = cos_a.acos();
    let a1 = base_ang + alpha;
    let a2 = base_ang - alpha;

    let ax1 = ax + cos_f32(a1) * ra;
    let ay1 = ay + sin_f32(a1) * ra;
    let ax2 = ax + cos_f32(a2) * ra;
    let ay2 = ay + sin_f32(a2) * ra;

    let bx1 = bx + cos_f32(a1) * rb;
    let by1 = by + sin_f32(a1) * rb;
    let bx2 = bx + cos_f32(a2) * rb;
    let by2 = by + sin_f32(a2) * rb;

    let large_a = u8::from(alpha < PI * 0.5);
    let large_b = u8::from(alpha > PI * 0.5);

    Some(format!(
        "M {ax1:.1} {ay1:.1} L {bx1:.1} {by1:.1} A {rb:.1} {rb:.1} 0 {large_b} 0 {bx2:.1} {by2:.1} L {ax2:.1} {ay2:.1} A {ra:.1} {ra:.1} 0 {large_a} 0 {ax1:.1} {ay1:.1} Z"
    ))
}

#[allow(clippy::too_many_arguments)]
fn draw_segment_dome(
    svg: &mut String,
    x: f32,
    y: f32,
    r: f32,
    ang: f32,
    kind: SegmentKind,
    hue: f32,
    seed: u32,
    is_root: bool,
) {
    if !is_root && matches!(kind, SegmentKind::Spike | SegmentKind::Tail) {
        return;
    }

    let rim = hsl_hex((hue + 0.03) % 1.0, 0.72, 0.87);
    let (fill, stroke, sw, stroke_op) = match kind {
        SegmentKind::Leaf => ("url(#leafShade)", "#C9FCE5", 0.75, 0.40),
        SegmentKind::Mouth => ("url(#mouthShade)", "#F6D4BE", 1.35, 0.88),
        SegmentKind::Shell => ("url(#shellShade)", "#EAFFF6", 1.9, 0.90),
        SegmentKind::Store => ("url(#storeShade)", "#FFF0C6", 0.85, 0.45),
        SegmentKind::Eye => ("#210512", "#DDFCF0", 1.35, 0.94),
        SegmentKind::Tail => ("url(#leafShade)", "#C9FCE5", 1.2, 0.85),
        SegmentKind::Spike => ("#D6F7E8", "#F2FFF8", 1.2, 0.92),
        _ => ("url(#bodyShade)", rim.as_str(), 0.75, 0.40),
    };

    let _ = writeln!(
        svg,
        r##"  <circle cx="{x:.1}" cy="{y:.1}" r="{r:.1}" fill="{fill}" stroke="{stroke}" stroke-opacity="{stroke_op:.2}" stroke-width="{sw:.2}"/>"##
    );

    if kind == SegmentKind::Eye {
        let cs = cos_f32(ang);
        let sn = sin_f32(ang);
        let _ = writeln!(
            svg,
            r##"  <circle cx="{px:.1}" cy="{py:.1}" r="{pr:.1}" fill="#14020B"/>
  <circle cx="{hx:.1}" cy="{hy:.1}" r="{hr:.1}" fill="#FFFFFF" fill-opacity="0.94"/>"##,
            px = x + cs * r * 0.16,
            py = y + sn * r * 0.16,
            pr = (r * 0.56).max(1.5),
            hx = x - r * 0.24,
            hy = y - r * 0.26,
            hr = (r * 0.22).max(0.9)
        );
        return;
    }

    if kind == SegmentKind::Shell && r > 5.0 {
        let _ = writeln!(
            svg,
            r##"  <circle cx="{x:.1}" cy="{y:.1}" r="{:.1}" fill="none" stroke="#B9F3DA" stroke-opacity="0.45" stroke-width="1.0"/>"##,
            r * 0.72
        );
    }

    // Crisp cytoplasmic organelle speckles inside the dome (like look/real.png)
    if r >= 4.0 && kind != SegmentKind::Mouth {
        let n_dots = ((r * 0.45) as usize).clamp(2, 6);
        let mut h = seed.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
        let dot_col = match kind {
            SegmentKind::Leaf => "#D8FFEE",
            SegmentKind::Store => "#FFF4CC",
            _ => "#E5FFF3",
        };
        for _ in 0..n_dots {
            h ^= h >> 16;
            h = h.wrapping_mul(0x7FEB_352D);
            let a = ((h & 0xFF) as f32 / 255.0) * 6.283_185_5;
            let rad = (0.15 + (((h >> 8) & 0xFF) as f32 / 255.0) * 0.55) * r;
            let dr = (0.9 + (((h >> 16) & 0xFF) as f32 / 255.0) * (r * 0.13)).min(2.6);
            let ox = x + cos_f32(a) * rad;
            let oy = y + sin_f32(a) * rad;
            let _ = writeln!(
                svg,
                r##"  <circle cx="{ox:.1}" cy="{oy:.1}" r="{dr:.1}" fill="{dot_col}" fill-opacity="0.56"/>"##
            );
        }
    }

    // Subtle upper-left backlit wet specular glint
    if r >= 4.5 {
        let _ = writeln!(
            svg,
            r##"  <ellipse cx="{:.1}" cy="{:.1}" rx="{:.1}" ry="{:.1}" transform="rotate(-32 {:.1} {:.1})" fill="#FFFFFF" fill-opacity="0.28"/>"##,
            x - r * 0.30,
            y - r * 0.32,
            r * 0.24,
            r * 0.12,
            x - r * 0.30,
            y - r * 0.32
        );
    }
}

fn hsl_hex(h: f32, s: f32, l: f32) -> String {
    let h = h.rem_euclid(1.0);
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue2rgb = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let r = (hue2rgb(h + 1.0 / 3.0) * 255.0).round().clamp(0.0, 255.0) as u8;
    let g = (hue2rgb(h) * 255.0).round().clamp(0.0, 255.0) as u8;
    let b = (hue2rgb(h - 1.0 / 3.0) * 255.0).round().clamp(0.0, 255.0) as u8;
    format!("#{r:02X}{g:02X}{b:02X}")
}
