//! h2s: command line front end of h2s-core.
//!
//!   h2s info <file>...
//!   h2s convert <in> -o <out> [--hdr 100] [--method mertens --sdr 100]
//!   h2s render  <in> -o <out.jpg> [--size 2400] [--hdr 100] [--method m --sdr 100] [--target sdr|hdr-uhdr]

use h2s_core::{tmo::Method, uhdr, Settings, Source};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("info") => info(&args[1..]),
        Some("convert") => convert(&args[1..]),
        Some("render") => render(&args[1..]),
        Some("rank") => rank(&args[1..]),
        _ => {
            eprintln!("usage:\n  h2s info <file>...\n  h2s convert <in> -o <out> [--hdr 100] [--method mertens|bt2390|guided|hable|clear|... --sdr 100] [--gm original|full]\n  h2s render <in> -o <out.jpg> [--size 2400] [--hdr 100] [--method m --sdr 100] [--uhdr [--gm original|full|2]]");
            return ExitCode::from(2);
        }
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

type R = Result<(), Box<dyn std::error::Error>>;

struct Opts {
    inputs: Vec<PathBuf>,
    out: Option<PathBuf>,
    size: Option<usize>,
    uhdr: bool,
    gm: uhdr::GainmapFormat,
    settings: Settings,
}

fn parse(args: &[String]) -> Result<Opts, Box<dyn std::error::Error>> {
    let mut o = Opts { inputs: vec![], out: None, size: None, uhdr: false, gm: uhdr::GainmapFormat::MatchOriginal, settings: Settings::default() };
    let (mut method, mut sdr) = (None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "-o" | "--out" => o.out = Some(val()?.into()),
            "--size" => o.size = Some(val()?.parse()?),
            "--hdr" => o.settings.hdr_strength = val()?.parse::<f32>()? / 100.0,
            "--method" => method = Some(val()?.parse::<Method>()?),
            "--sdr" => sdr = Some(val()?.parse::<f32>()? / 100.0),
            "--uhdr" => o.uhdr = true,
            "--gm" => {
                o.gm = match val()?.as_str() {
                    "full" => uhdr::GainmapFormat::Full,
                    "original" => uhdr::GainmapFormat::MatchOriginal,
                    n => uhdr::GainmapFormat::Scaled(n.parse().map_err(|_| "--gm full|original|<n>")?),
                }
            }
            s if s.starts_with('-') => return Err(format!("unknown option {s}").into()),
            s => o.inputs.push(s.into()),
        }
    }
    if let Some(m) = method {
        o.settings.sdr = Some((m, sdr.unwrap_or(1.0)));
    } else if sdr.is_some() {
        return Err("--sdr needs --method".into());
    }
    Ok(o)
}

fn info(args: &[String]) -> R {
    for p in &parse(args)?.inputs {
        let data = std::fs::read(p)?;
        let len = data.len();
        match Source::from_bytes(data) {
            Ok(src) => {
                let c = &src.container;
                let m = &c.meta;
                let base = h2s_core::jpeg::decode(c.primary_bytes())?;
                let gm = h2s_core::jpeg::decode(c.gainmap_bytes())?;
                let q = h2s_core::jpeg::EncodeSettings::from_jpeg(c.primary_bytes())?;
                println!(
                    "{}: {} bytes, base {}x{} (sampling {}x{}, ICC {}), gain map {}x{}x{} ({} bytes), other images {}\n  meta[{}] headroom {:.3} stops, gain {:.5}..{:.5}, gamma {}, offsets {}/{}",
                    p.display(), len, base.width, base.height, q.sampling.0, q.sampling.1,
                    c.icc.as_ref().map(|i| format!("{} bytes", i.len())).unwrap_or("none".into()),
                    gm.width, gm.height, gm.channels, c.gainmap.len(), c.others.len(),
                    c.meta_source, m.cap_max, m.gain_min[0], m.gain_max[0], m.gamma[0], m.offset_sdr[0], m.offset_hdr[0],
                );
            }
            Err(e) => println!("{}: skipped ({e})", p.display()),
        }
    }
    Ok(())
}

fn convert(args: &[String]) -> R {
    let o = parse(args)?;
    let out = o.out.ok_or("-o <out> is required")?;
    let [input] = o.inputs.as_slice() else { return Err("exactly one input".into()) };
    let t = Instant::now();
    let src = Source::from_bytes(std::fs::read(input)?)?;
    let bytes = src.export(&o.settings, o.gm)?;
    std::fs::write(&out, &bytes)?;
    println!("{} -> {} ({:?}, {} bytes, {:.2}s)", input.display(), out.display(), o.settings.export_kind(), bytes.len(), t.elapsed().as_secs_f32());
    Ok(())
}

/// Render at a reduced size, for comparisons with the Python prototype.
fn render(args: &[String]) -> R {
    let o = parse(args)?;
    let out = o.out.ok_or("-o <out> is required")?;
    let [input] = o.inputs.as_slice() else { return Err("exactly one input".into()) };
    let t = Instant::now();
    let src = Source::from_bytes(std::fs::read(input)?)?;
    let d = src.decode(o.size)?;
    let (sdr, hdr) = d.render(&o.settings);
    let px = h2s_core::to_srgb_u8(&sdr);
    let bytes = if o.uhdr {
        uhdr::encode(&px, sdr.w, sdr.h, &hdr, &uhdr::EncodeParams {
            original_primary: src.container.primary_bytes(),
            original_gainmap: Some(src.container.gainmap_bytes()),
            gainmap: o.gm,
            cap_max: d.meta.cap_max * o.settings.hdr_strength,
        })?
    } else {
        h2s_core::jpeg::encode(&px, sdr.w, sdr.h, 3, &Default::default())?
    };
    std::fs::write(&out, &bytes)?;
    println!("{} -> {} ({}x{}, {:.2}s)", input.display(), out.display(), sdr.w, sdr.h, t.elapsed().as_secs_f32());
    Ok(())
}

/// Order SDR candidates (camera + methods at 100 %) by TMQI against the HDR (ADR 0009).
fn rank(args: &[String]) -> R {
    let o = parse(args)?;
    let size = o.size.unwrap_or(1024);
    for input in &o.inputs {
        let t = Instant::now();
        let src = Source::from_bytes(std::fs::read(input)?)?;
        let d = src.decode(Some(size))?;
        let (hdr, _) = d.hdr(o.settings.hdr_strength);
        // similarity (used by the app) and TMQI (former criterion) side by side
        let sim = h2s_core::similarity::Reference::new(&hdr);
        let tmqi = h2s_core::tmqi::Reference::new(&hdr);
        let mut rows = vec![("camera".to_string(), sim.score(&d.base), tmqi.score(&d.base).q)];
        for m in Method::DEFAULTS {
            let sdr = d.tone_mapped(m);
            rows.push((m.to_string(), sim.score(&sdr), tmqi.score(&sdr).q));
        }
        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
        let list: Vec<String> = rows.iter().map(|(m, s, q)| format!("{m} {:.4} (TMQI {q:.3})", -s)).collect();
        println!("{}: {}  [{:.2}s]", input.display(), list.join(" > "), t.elapsed().as_secs_f32());
    }
    Ok(())
}
