//! Capture the actual native preview and check the supplied handoff's reference routes.
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use image::ImageReader;
use serde_json::Value;

fn compare(expected: &Path, actual: &Path) -> Result<f64, String> {
    let load = |path: &Path| -> Result<image::RgbImage, String> {
        let reader = ImageReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(reader.decode().map_err(|e| format!("{}: {e}", path.display()))?.into_rgb8())
    };
    let expected = load(expected)?;
    let actual = load(actual)?;
    if actual.dimensions() != expected.dimensions() {
        return Err(format!("capture {:?}, expected {:?}", actual.dimensions(), expected.dimensions()));
    }
    let matching = expected.pixels().zip(actual.pixels()).filter(|(a, b)| a.0.iter().zip(b.0).all(|(a, b)| a.abs_diff(b) <= 2)).count();
    Ok(100.0 * matching as f64 / (u64::from(expected.width()) * u64::from(expected.height())).max(1) as f64)
}

fn binary() -> Result<PathBuf, String> {
    let output = super::cargo()
        .args(["build", "-p", "artcraft-launcher", "--message-format=json-render-diagnostics"])
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("Could not build the desktop launcher".into());
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|message| {
            (message.pointer("/target/name")?.as_str()? == "artcraft-launcher")
                .then(|| message.get("executable")?.as_str().map(PathBuf::from))
                .flatten()
        })
        .ok_or_else(|| "Cargo did not report the launcher executable".into())
}

pub fn run(args: &[&str]) -> Result<(), String> {
    let [handoff, output] = args else {
        return Err("usage: cargo xtask design-verify <handoff> <output>".into());
    };
    let spec = Path::new(handoff).join("spec");
    let tests: Value =
        serde_json::from_slice(&fs::read(spec.join("acceptance-tests.json")).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let routes = tests["goldenRoutes"].as_array().filter(|routes| !routes.is_empty()).ok_or("Handoff has no golden routes")?;
    let threshold = tests["acceptanceThresholdPct"].as_f64().filter(|n| (0.0..=100.0).contains(n)).ok_or("Invalid threshold")?;
    fs::create_dir_all(output).map_err(|e| e.to_string())?;
    let out = fs::canonicalize(output).map_err(|e| e.to_string())?;
    let reference = fs::canonicalize(spec.join("golden-renders")).map_err(|e| e.to_string())?;
    if out == reference {
        return Err("Choose a capture directory separate from the reference images".into());
    }
    let launcher = binary()?;
    let mut report = String::from("route\tmatching_pixels_percent\n");
    let mut failed = 0;
    for entry in routes {
        let id = entry["id"]
            .as_str()
            .filter(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            .ok_or("Invalid route ID")?;
        let route = entry["route"].as_str().ok_or("Invalid route")?;
        let file = format!("{id}.png");
        let capture = out.join(&file);
        let mut command = Command::new(&launcher);
        command.arg("--mock-state").arg(spec.join("mock-state.json")).arg("--mock-route").arg(route).arg("--mock-capture").arg(&capture);
        super::run(command, route)?;
        let score = compare(&reference.join(file), &capture)?;
        println!("{id}  {score:.2}%");
        writeln!(report, "{id}\t{score:.2}").map_err(|e| e.to_string())?;
        if score < threshold {
            failed += 1;
        }
    }
    fs::write(out.join("comparison.tsv"), report).map_err(|e| e.to_string())?;
    if failed > 0 {
        return Err(format!("{failed} of {} routes below {threshold}%", routes.len()));
    }
    Ok(())
}
