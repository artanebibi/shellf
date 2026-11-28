//! Developer tasks for shellf. Never shipped, never touches the network.
//!
//! `cargo run -p xtask -- geo <raw-dir>`: reads the GeoNames files downloaded by
//! `scripts/fetch-geo-data.sh` and writes the compact data files in `assets/geo/`.
//!
//! `cargo run -p xtask --release -- borders <raw-dir>`: reads the Natural Earth countries
//! downloaded by `scripts/fetch-map-data.sh` and writes `assets/geo/borders.bin`.

mod borders;
mod geo;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [cmd, raw] if cmd == "geo" => run_geo(Path::new(raw)),
        [cmd, raw] if cmd == "borders" => run_borders(Path::new(raw)),
        _ => Err("usage: cargo run -p xtask -- geo|borders <raw-dir>".to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask: {e}");
            ExitCode::FAILURE
        }
    }
}

fn read(dir: &Path, name: &str) -> Result<String, String> {
    std::fs::read_to_string(dir.join(name)).map_err(|e| format!("reading {name}: {e}"))
}

fn run_geo(raw: &Path) -> Result<(), String> {
    let input = geo::Input {
        country_info: read(raw, "countryInfo.txt")?,
        admin1: read(raw, "admin1CodesASCII.txt")?,
        cities: read(raw, "cities15000.txt")?,
    };
    let out = geo::generate(&input)?;
    let dir = workspace_root().join("assets").join("geo");
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating assets/geo: {e}"))?;
    for (name, text) in [
        (geo::COUNTRIES_FILE, &out.countries),
        (geo::ADMIN1_FILE, &out.admin1),
        (geo::CITIES_FILE, &out.cities),
    ] {
        std::fs::write(dir.join(name), text).map_err(|e| format!("writing {name}: {e}"))?;
        println!("wrote assets/geo/{name} ({} bytes)", text.len());
    }
    println!("{}", out.summary);
    Ok(())
}

fn run_borders(raw: &Path) -> Result<(), String> {
    let (bytes, summary) = borders::generate(raw)?;
    let path = workspace_root()
        .join("assets")
        .join("geo")
        .join(borders::OUTPUT);
    std::fs::write(&path, &bytes).map_err(|e| format!("writing {}: {e}", borders::OUTPUT))?;
    println!(
        "wrote assets/geo/{} ({} bytes)",
        borders::OUTPUT,
        bytes.len()
    );
    println!("{summary}");
    Ok(())
}

fn workspace_root() -> PathBuf {
    // xtask lives one level below the workspace root.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}
