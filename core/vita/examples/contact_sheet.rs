//! Render an SVG contact sheet of living evolved creatures in Rheinberg illumination.
//!
//! Usage:
//!   cargo run -p vita --release --example contact_sheet -- --seed 1 --steps 200000 --out sheet.svg

use std::env;
use std::fmt::Write as _;
use std::fs;

use vita::math::{cos_f32, sin_f32};
use vita::{Laws, SegmentKind, World};

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut seed: u64 = 1;
    let mut steps: u64 = 200_000;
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
                steps = args[i + 1].parse().unwrap_or(200_000);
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

    // Pick a diverse set of living creatures via round-robin across living species
    // (preferring mature, multi-segment specimens first), so every clade is represented.
    let mut order: Vec<usize> = (0..world.creatures.len()).collect();
    order.sort_by(|&a, &b| {
        let ca = &world.creatures[a];
        let cb = &world.creatures[b];
        let adult_a = u8::from(ca.growth >= 0.90);
        let adult_b = u8::from(cb.growth >= 0.90);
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
    // Sort clades by descending population (largest & most interesting first)
    groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));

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
        "Wrote {} ({} specimens from pop={}, species={}, mean_segs={:.2})",
        out_path,
        chosen.len(),
        st.population,
        st.living_species,
        st.mean_segments
    );
}

fn render_svg(world: &World, chosen: &[usize], seed: u64, steps: u64) -> String {
    let cols = 6_usize;
    let rows = chosen.len().div_ceil(cols).max(1);
    let cell_w = 210.0_f32;
    let cell_h = 220.0_f32;
    let pad_x = 36.0_f32;
    let header_h = 84.0_f32;
    let footer_h = 46.0_f32;
    let width = pad_x * 2.0 + cols as f32 * cell_w;
    let height = header_h + rows as f32 * cell_h + footer_h;

    let st = world.stats();
    let mut svg = String::with_capacity(64 * 1024);

    let _ = writeln!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:.0} {height:.0}" width="{width:.0}" height="{height:.0}">"##
    );
    let _ = writeln!(
        svg,
        r##"<defs>
  <radialGradient id="field" cx="50%" cy="45%" r="68%">
    <stop offset="0%" stop-color="#6E1640"/>
    <stop offset="58%" stop-color="#5B1033"/>
    <stop offset="100%" stop-color="#3C0820"/>
  </radialGradient>
  <radialGradient id="dish" cx="46%" cy="42%" r="55%">
    <stop offset="0%" stop-color="#7A1D49" stop-opacity="0.45"/>
    <stop offset="75%" stop-color="#4A0B29" stop-opacity="0.32"/>
    <stop offset="100%" stop-color="#2E0518" stop-opacity="0.55"/>
  </radialGradient>
  <filter id="softGlow" x="-25%" y="-25%" width="150%" height="150%">
    <feGaussianBlur stdDeviation="1.4" result="blur"/>
    <feMerge>
      <feMergeNode in="blur"/>
      <feMergeNode in="SourceGraphic"/>
    </feMerge>
  </filter>
</defs>
<rect width="100%" height="100%" fill="url(#field)"/>"##
    );

    // Header in Rheinberg specimen pale mint (#B9F3DA)
    let _ = writeln!(
        svg,
        r##"<text x="{pad_x}" y="40" fill="#B9F3DA" font-family="Familjen Grotesk, Inter, system-ui, sans-serif" font-size="22" font-weight="500">Vita specimen sheet — seed {seed}, step {steps}</text>
    <text x="{pad_x}" y="64" fill="#B9F3DA" fill-opacity="0.78" font-family="Familjen Grotesk, Inter, system-ui, sans-serif" font-size="13">Population {pop} · Living species {sp} (ever {ever}) · Mean segments {segs:.2} · Mean generation {gen:.1} · Kills {kills}</text>"##,
        pop = st.population,
        sp = st.living_species,
        ever = st.total_species_ever,
        segs = st.mean_segments,
        gen = st.mean_generation,
        kills = st.total_kills
    );

    for (slot, &ci) in chosen.iter().enumerate() {
        let col = slot % cols;
        let row = slot / cols;
        let cx = pad_x + (col as f32 + 0.5) * cell_w;
        let cy = header_h + (row as f32 + 0.45) * cell_h;
        let dish_r = 80.0_f32;

        // Subtle circular microscope dish well
        let _ = writeln!(
            svg,
            r##"<circle cx="{cx:.1}" cy="{cy:.1}" r="{dish_r:.1}" fill="url(#dish)" stroke="#B9F3DA" stroke-opacity="0.16" stroke-width="1"/>"##
        );

        let c = &world.creatures[ci];
        let sp_name = world.ecology.species_name(c.species);

        // Compute bounding box of creature segments in local coordinates rotated so root faces right (+x)
        let root_ang = c.segs[0].angle;
        let cos_r = cos_f32(-root_ang);
        let sin_r = sin_f32(-root_ang);

        let mut pts: Vec<(f32, f32, f32, f32, SegmentKind, f32)> = Vec::with_capacity(c.segs.len());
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
            let ext = s.radius
                * if s.kind == SegmentKind::Tail {
                    1.8
                } else {
                    1.25
                };
            min_x = min_x.min(lx - ext);
            max_x = max_x.max(lx + ext);
            min_y = min_y.min(ly - ext);
            max_y = max_y.max(ly + ext);
            let hue = (c.genome.hue + s.hue_offset).rem_euclid(1.0);
            pts.push((lx, ly, s.radius, lang, s.kind, hue));
        }

        let span = (max_x - min_x).max(max_y - min_y).max(18.0);
        let scale = ((dish_r * 1.48) / span).clamp(1.1, 3.8);
        let mid_x = (min_x + max_x) * 0.5;
        let mid_y = (min_y + max_y) * 0.5;

        let _ = writeln!(svg, r##"<g filter="url(#softGlow)">"##);

        // Draw connecting translucent cytoplasm ligaments between parent & child first
        for (idx, s) in c.segs.iter().enumerate().skip(1) {
            let pi = (s.parent as usize).min(pts.len() - 1);
            let (px, py, _, _, _, _) = pts[pi];
            let (sx, sy, sr, _, _, hue) = pts[idx];
            let x1 = cx + (px - mid_x) * scale;
            let y1 = cy + (py - mid_y) * scale;
            let x2 = cx + (sx - mid_x) * scale;
            let y2 = cy + (sy - mid_y) * scale;
            let stroke_col = hsl_hex(hue, 0.62, 0.78);
            let sw = (sr * scale * 0.42).clamp(1.5, 6.0);
            let _ = writeln!(
                svg,
                r##"  <line x1="{x1:.1}" y1="{y1:.1}" x2="{x2:.1}" y2="{y2:.1}" stroke="{stroke_col}" stroke-opacity="0.32" stroke-width="{sw:.1}" stroke-linecap="round"/>"##
            );
        }

        // Draw tails behind body, then body/organs, then eyes/spikes on top
        for pass in 0..3 {
            for &(lx, ly, r, ang, kind, hue) in &pts {
                let layer = match kind {
                    SegmentKind::Tail => 0,
                    SegmentKind::Eye | SegmentKind::Spike | SegmentKind::Mouth => 2,
                    _ => 1,
                };
                if layer != pass {
                    continue;
                }
                let sx = cx + (lx - mid_x) * scale;
                let sy = cy + (ly - mid_y) * scale;
                let sr = (r * scale).max(2.6);
                draw_segment(&mut svg, sx, sy, sr, ang, kind, hue);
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
<text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="#B9F3DA" fill-opacity="0.68" font-family="Familjen Grotesk, Inter, system-ui, sans-serif" font-size="11">{} segs · gen {} · {}</text>"##,
            label_y + 15.0,
            c.segs.len(),
            c.generation,
            kind_tag
        );
    }

    let foot_y = height - 16.0;
    let _ = writeln!(
        svg,
        r##"<text x="{pad_x}" y="{foot_y:.1}" fill="#B9F3DA" fill-opacity="0.65" font-family="Familjen Grotesk, Inter, system-ui, sans-serif" font-size="11">Key: B body · L leaf · M mouth · T tail · E eye · K spike · S shell · V store (Rheinberg illumination #5B1033 / #B9F3DA)</text>
</svg>"##
    );
    svg
}

fn draw_segment(svg: &mut String, x: f32, y: f32, r: f32, ang: f32, kind: SegmentKind, hue: f32) {
    let cs = cos_f32(ang);
    let sn = sin_f32(ang);
    let deg = ang * 180.0 / core::f32::consts::PI;

    let fill = hsl_hex(hue, 0.58, 0.72);
    let rim = hsl_hex((hue + 0.04) % 1.0, 0.78, 0.88);
    let fringe = hsl_hex((hue + 0.88) % 1.0, 0.72, 0.74);

    match kind {
        SegmentKind::Tail => {
            // Tapered translucent undulating fin membrane
            let rx = r * 1.75;
            let ry = r * 0.55;
            let _ = writeln!(
                svg,
                r##"  <g transform="translate({x:.1} {y:.1}) rotate({deg:.1})">
    <path d="M {x0:.1} 0 Q {xm:.1} {ym:.1} {x1:.1} 0 Q {xm:.1} {yn:.1} {x0:.1} 0 Z" fill="{fill}" fill-opacity="0.28" stroke="{rim}" stroke-opacity="0.82" stroke-width="1.2"/>
    <line x1="{x0:.1}" y1="0" x2="{xmid:.1}" y2="0" stroke="{rim}" stroke-opacity="0.45" stroke-width="1"/>
  </g>"##,
                x0 = -r * 0.65,
                xm = r * 0.35,
                ym = -ry * 1.45,
                yn = ry * 1.45,
                x1 = rx,
                xmid = rx * 0.72
            );
        }
        SegmentKind::Leaf => {
            // Translucent chloroplast frond with luminous chlorophyll granules
            let leaf_fill = hsl_hex((hue * 0.35 + 0.34).rem_euclid(1.0), 0.72, 0.72);
            let _ = writeln!(
                svg,
                r##"  <ellipse cx="{x:.1}" cy="{y:.1}" rx="{rx:.1}" ry="{ry:.1}" transform="rotate({deg:.1} {x:.1} {y:.1})" fill="{leaf_fill}" fill-opacity="0.32" stroke="{rim}" stroke-opacity="0.88" stroke-width="1.4"/>
  <circle cx="{ox1:.1}" cy="{oy1:.1}" r="{or:.1}" fill="#D6FFE9" fill-opacity="0.52"/>
  <circle cx="{ox2:.1}" cy="{oy2:.1}" r="{or2:.1}" fill="#9FF5C7" fill-opacity="0.48"/>"##,
                rx = r * 1.15,
                ry = r * 0.88,
                ox1 = x + cs * r * 0.28,
                oy1 = y + sn * r * 0.28,
                or = (r * 0.24).max(1.2),
                ox2 = x - cs * r * 0.24 - sn * r * 0.16,
                oy2 = y - sn * r * 0.24 + cs * r * 0.16,
                or2 = (r * 0.19).max(1.0)
            );
        }
        SegmentKind::Mouth => {
            // Warm coral-tinted feeding oral ring with delicate mandibles
            let m_fill = hsl_hex((hue * 0.3 + 0.05).rem_euclid(1.0), 0.82, 0.74);
            let _ = writeln!(
                svg,
                r##"  <g transform="translate({x:.1} {y:.1}) rotate({deg:.1})">
    <circle cx="0" cy="0" r="{r:.1}" fill="{m_fill}" fill-opacity="0.34" stroke="#FFD7B5" stroke-opacity="0.90" stroke-width="1.5"/>
    <path d="M {p1:.1} {p2:.1} Q {p3:.1} {p4:.1} {p5:.1} {p6:.1}" fill="none" stroke="#FFE7CC" stroke-width="1.4" stroke-linecap="round"/>
    <path d="M {p1:.1} {n2:.1} Q {p3:.1} {n4:.1} {p5:.1} {n6:.1}" fill="none" stroke="#FFE7CC" stroke-width="1.4" stroke-linecap="round"/>
  </g>"##,
                p1 = r * 0.2,
                p2 = -r * 0.55,
                p3 = r * 1.05,
                p4 = -r * 0.45,
                p5 = r * 1.25,
                p6 = -r * 0.12,
                n2 = r * 0.55,
                n4 = r * 0.45,
                n6 = r * 0.12
            );
        }
        SegmentKind::Spike => {
            // Sharp refractive crystalline barb
            let _ = writeln!(
                svg,
                r##"  <g transform="translate({x:.1} {y:.1}) rotate({deg:.1})">
    <polygon points="{tip:.1},0 {bx:.1},{by:.1} {bx:.1},{bn:.1}" fill="#FFF1E6" fill-opacity="0.45" stroke="#FFF4D6" stroke-width="1.3" stroke-linejoin="round"/>
  </g>"##,
                tip = r * 1.65,
                bx = -r * 0.65,
                by = -r * 0.68,
                bn = r * 0.68
            );
        }
        SegmentKind::Eye => {
            // Refractive optical vesicle with dark pigment cup & bright lens highlight
            let _ = writeln!(
                svg,
                r##"  <circle cx="{x:.1}" cy="{y:.1}" r="{r:.1}" fill="#E9FFF7" fill-opacity="0.45" stroke="#FFFFFF" stroke-opacity="0.92" stroke-width="1.2"/>
  <circle cx="{px:.1}" cy="{py:.1}" r="{pr:.1}" fill="#260616" fill-opacity="0.92"/>
  <circle cx="{hx:.1}" cy="{hy:.1}" r="{hr:.1}" fill="#FFFFFF" fill-opacity="0.9"/>"##,
                px = x + cs * r * 0.28,
                py = y + sn * r * 0.28,
                pr = (r * 0.46).max(1.6),
                hx = x + cs * r * 0.12 - sn * r * 0.18,
                hy = y + sn * r * 0.12 + cs * r * 0.18,
                hr = (r * 0.18).max(0.9)
            );
        }
        SegmentKind::Shell => {
            // Thick double-rimmed refractive carapace
            let _ = writeln!(
                svg,
                r##"  <circle cx="{x:.1}" cy="{y:.1}" r="{r:.1}" fill="{fill}" fill-opacity="0.22" stroke="{rim}" stroke-opacity="0.95" stroke-width="2.4"/>
  <circle cx="{x:.1}" cy="{y:.1}" r="{ri:.1}" fill="none" stroke="{fringe}" stroke-opacity="0.55" stroke-width="1.0"/>"##,
                ri = (r * 0.72).max(1.2)
            );
        }
        SegmentKind::Store => {
            // Luminous lipid/energy vacuole
            let _ = writeln!(
                svg,
                r##"  <circle cx="{x:.1}" cy="{y:.1}" r="{r:.1}" fill="#FFE8A3" fill-opacity="0.26" stroke="{rim}" stroke-opacity="0.86" stroke-width="1.3"/>
  <circle cx="{x:.1}" cy="{y:.1}" r="{vr:.1}" fill="#FFF2BF" fill-opacity="0.44"/>"##,
                vr = r * 0.56
            );
        }
        SegmentKind::Body => {
            // Wet backlit translucent cell with subtle fringe and soft nucleus
            let _ = writeln!(
                svg,
                r##"  <circle cx="{fx:.1}" cy="{fy:.1}" r="{r:.1}" fill="none" stroke="{fringe}" stroke-opacity="0.32" stroke-width="1.2"/>
  <circle cx="{x:.1}" cy="{y:.1}" r="{r:.1}" fill="{fill}" fill-opacity="0.26" stroke="{rim}" stroke-opacity="0.88" stroke-width="1.5"/>
  <circle cx="{nx:.1}" cy="{ny:.1}" r="{nr:.1}" fill="{rim}" fill-opacity="0.30"/>"##,
                fx = x + 0.9,
                fy = y - 0.7,
                nx = x - r * 0.18,
                ny = y - r * 0.12,
                nr = (r * 0.34).max(1.4)
            );
        }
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
