//! `blotter normalize` — apply a mapping config to a raw source CSV.

use anyhow::{anyhow, Context, Result};
use serde::Serialize;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::cli::NormalizeArgs;
use crate::config::{parse_datetime, MappingConfig};
use crate::schema::{NormalizedIncident, SCHEMA_FIELDS};

pub fn run(args: &NormalizeArgs) -> Result<()> {
    let cfg = MappingConfig::load(&args.config)?;
    let summary = normalize_file(&cfg, &args.input, &args.output)?;

    eprintln!(
        "blotter: normalized {} rows ({} skipped) -> {}",
        summary.written,
        summary.skipped.len(),
        args.output.display()
    );
    for s in &summary.skipped {
        eprintln!("  skipped row {}: {}", s.0, s.1);
    }
    Ok(())
}

#[derive(Serialize)]
pub struct NormalizeSummary {
    pub written: usize,
    pub skipped: Vec<(usize, String)>,
}

/// Pure-ish core used by both the CLI and tests.
pub fn normalize_file(
    cfg: &MappingConfig,
    input: &Path,
    output: &Path,
) -> Result<NormalizeSummary> {
    let same_file = if input == output {
        true
    } else if output.exists() {
        let same_path = match (std::fs::canonicalize(input), std::fs::canonicalize(output)) {
            (Ok(input_path), Ok(output_path)) => input_path == output_path,
            _ => false,
        };
        #[cfg(unix)]
        {
            same_path
                || match (std::fs::metadata(input), std::fs::metadata(output)) {
                    (Ok(input_metadata), Ok(output_metadata)) => {
                        input_metadata.dev() == output_metadata.dev()
                            && input_metadata.ino() == output_metadata.ino()
                    }
                    _ => false,
                }
        }
        #[cfg(not(unix))]
        {
            same_path
        }
    } else {
        false
    };
    if same_file {
        return Err(anyhow!("input and output CSV must be different files"));
    }

    let mut rdr = csv::ReaderBuilder::new()
        .flexible(false)
        .from_path(input)
        .with_context(|| format!("opening input CSV {}", input.display()))?;

    let headers = rdr.headers()?.clone();
    let col = |name: &Option<String>| -> Result<Option<usize>> {
        match name {
            None => Ok(None),
            Some(n) => headers
                .iter()
                .position(|h| h == n)
                .map(Some)
                .ok_or_else(|| anyhow!("input CSV has no column {:?}", n)),
        }
    };
    let col_req = |name: &str| -> Result<usize> {
        headers
            .iter()
            .position(|h| h == name)
            .ok_or_else(|| anyhow!("input CSV has no column {:?}", name))
    };

    let idx_id = col_req(&cfg.columns.incident_id)?;
    let idx_dt = col_req(&cfg.columns.datetime)?;
    let idx_cat = col_req(&cfg.columns.category)?;
    let idx_desc = col(&cfg.columns.description)?;
    let idx_lat = col(&cfg.columns.latitude)?;
    let idx_lon = col(&cfg.columns.longitude)?;
    let idx_dist = col(&cfg.columns.district_or_neighborhood)?;
    let idx_url = col(&cfg.columns.source_url)?;

    let get = |rec: &csv::StringRecord, idx: Option<usize>| -> String {
        idx.and_then(|i| rec.get(i))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };

    let mut incidents = Vec::new();
    let mut skipped: Vec<(usize, String)> = Vec::new();

    for (i, rec) in rdr.records().enumerate() {
        let row_num = i + 1; // 1-based, excluding header
        let rec = match rec {
            Ok(r) => r,
            Err(e) => {
                skipped.push((row_num, format!("CSV parse error: {}", e)));
                continue;
            }
        };

        match build_incident(
            cfg, &rec, idx_id, idx_dt, idx_cat, idx_desc, idx_lat, idx_lon, idx_dist, idx_url, &get,
        ) {
            Ok(incident) => incidents.push(incident),
            Err(e) => skipped.push((row_num, e.to_string())),
        }
    }
    drop(rdr);

    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
    }
    let mut wtr = csv::Writer::from_path(output)
        .with_context(|| format!("opening output CSV {}", output.display()))?;
    wtr.write_record(SCHEMA_FIELDS)?;
    for incident in &incidents {
        write_incident(&mut wtr, incident)?;
    }
    wtr.flush()?;

    Ok(NormalizeSummary {
        written: incidents.len(),
        skipped,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_incident(
    cfg: &MappingConfig,
    rec: &csv::StringRecord,
    idx_id: usize,
    idx_dt: usize,
    idx_cat: usize,
    idx_desc: Option<usize>,
    idx_lat: Option<usize>,
    idx_lon: Option<usize>,
    idx_dist: Option<usize>,
    idx_url: Option<usize>,
    get: &dyn Fn(&csv::StringRecord, Option<usize>) -> String,
) -> Result<NormalizedIncident> {
    let incident_id = get(rec, Some(idx_id));
    if incident_id.is_empty() {
        return Err(anyhow!("missing incident_id"));
    }

    let raw_dt = get(rec, Some(idx_dt));
    let datetime = parse_datetime(&raw_dt, &cfg.datetime_format)?;

    let raw_cat = get(rec, Some(idx_cat));
    let category = cfg.remap_category(&raw_cat);

    let opt_str = |v: String| if v.is_empty() { None } else { Some(v) };
    let opt_f64 = |name: &str, v: String| -> Result<Option<f64>> {
        if v.is_empty() {
            return Ok(None);
        }
        match v.parse::<f64>() {
            Ok(n) if n.is_finite() => Ok(Some(n)),
            _ => Err(anyhow!("invalid {name} value {v:?}")),
        }
    };

    Ok(NormalizedIncident {
        incident_id,
        datetime,
        category,
        description: get(rec, idx_desc),
        latitude: opt_f64("latitude", get(rec, idx_lat))?,
        longitude: opt_f64("longitude", get(rec, idx_lon))?,
        district_or_neighborhood: opt_str(get(rec, idx_dist)),
        source_city: cfg.source_city.clone(),
        source_url: opt_str(get(rec, idx_url)),
    })
}

fn write_incident(wtr: &mut csv::Writer<std::fs::File>, i: &NormalizedIncident) -> Result<()> {
    wtr.write_record([
        i.incident_id.as_str(),
        i.datetime.as_str(),
        i.category.as_str(),
        i.description.as_str(),
        &i.latitude.map(|v| v.to_string()).unwrap_or_default(),
        &i.longitude.map(|v| v.to_string()).unwrap_or_default(),
        i.district_or_neighborhood.as_deref().unwrap_or(""),
        i.source_city.as_str(),
        i.source_url.as_deref().unwrap_or(""),
    ])?;
    Ok(())
}

/// Read a normalized CSV back into records (used by stats / to-json / tests).
pub fn read_normalized(path: &Path) -> Result<Vec<NormalizedIncident>> {
    let mut rdr = csv::Reader::from_path(path)
        .with_context(|| format!("opening normalized CSV {}", path.display()))?;
    let mut out = Vec::new();
    for rec in rdr.deserialize() {
        out.push(rec?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn create_file_symlink(original: &Path, link: &Path) {
        std::os::unix::fs::symlink(original, link).unwrap();
    }

    #[cfg(windows)]
    fn create_file_symlink(original: &Path, link: &Path) {
        std::os::windows::fs::symlink_file(original, link).unwrap();
    }

    fn basic_config() -> MappingConfig {
        toml::from_str(
            r#"
            source_city = "Testville"
            datetime_format = "%Y-%m-%d"
            [columns]
            incident_id = "ID"
            datetime = "WHEN"
            category = "TYPE"
            "#,
        )
        .unwrap()
    }

    #[test]
    fn skips_rows_with_invalid_coordinates() {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("input.csv");
        let output = tmp.path().join("output.csv");
        std::fs::write(
            &input,
            "ID,WHEN,TYPE,LAT,LON\nA1,2026-01-01,TEST,42.5,-71.2\nA2,2026-01-02,TEST,not-a-latitude,-71.2\n",
        )
        .unwrap();
        let cfg: MappingConfig = toml::from_str(
            r#"
            source_city = "Testville"
            datetime_format = "%Y-%m-%d"
            [columns]
            incident_id = "ID"
            datetime = "WHEN"
            category = "TYPE"
            latitude = "LAT"
            longitude = "LON"
            "#,
        )
        .unwrap();

        let summary = normalize_file(&cfg, &input, &output).unwrap();

        assert_eq!(summary.written, 1);
        assert_eq!(summary.skipped.len(), 1);
        assert_eq!(summary.skipped[0].0, 2);
        assert!(summary.skipped[0].1.contains("invalid latitude"));
        let rows = read_normalized(&output).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].incident_id, "A1");
    }

    #[test]
    fn rejects_input_as_output_without_overwriting() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("incidents.csv");
        let original = "ID,WHEN,TYPE\nA1,2026-01-01,TEST\n";
        std::fs::write(&path, original).unwrap();
        let cfg: MappingConfig = toml::from_str(
            r#"
            source_city = "Testville"
            datetime_format = "%Y-%m-%d"
            [columns]
            incident_id = "ID"
            datetime = "WHEN"
            category = "TYPE"
            "#,
        )
        .unwrap();

        let err = normalize_file(&cfg, &path, &path).err().unwrap();

        assert!(err.to_string().contains("different files"));
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_hard_linked_output_without_overwriting_input() {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("input.csv");
        let output = tmp.path().join("output.csv");
        let original = "ID,WHEN,TYPE\nA1,2026-01-01,TEST\n";
        std::fs::write(&input, original).unwrap();
        std::fs::hard_link(&input, &output).unwrap();
        let cfg: MappingConfig = toml::from_str(
            r#"
            source_city = "Testville"
            datetime_format = "%Y-%m-%d"
            [columns]
            incident_id = "ID"
            datetime = "WHEN"
            category = "TYPE"
            "#,
        )
        .unwrap();

        let err = normalize_file(&cfg, &input, &output)
            .err()
            .expect("a hard-linked output should be rejected");

        assert!(err.to_string().contains("different files"));
        assert_eq!(std::fs::read_to_string(input).unwrap(), original);
        assert_eq!(std::fs::read_to_string(output).unwrap(), original);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn rejects_output_symlink_to_input_without_overwriting_input() {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("input.csv");
        let output = tmp.path().join("output.csv");
        let original = "ID,WHEN,TYPE\nA1,2026-01-01,TEST\n";
        std::fs::write(&input, original).unwrap();
        create_file_symlink(&input, &output);

        let err = normalize_file(&basic_config(), &input, &output)
            .err()
            .expect("an output symlink to the input should be rejected");

        assert!(err.to_string().contains("different files"));
        assert_eq!(std::fs::read_to_string(input).unwrap(), original);
        assert_eq!(std::fs::read_to_string(output).unwrap(), original);
    }

    #[test]
    fn normalizing_existing_output_replaces_contents_and_preserves_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("input.csv");
        let output = tmp.path().join("output.csv");
        std::fs::write(&input, "ID,WHEN,TYPE\nA1,2026-01-01,TEST\n").unwrap();
        std::fs::write(&output, "stale,output\nmust,be-replaced\n").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&output, std::fs::Permissions::from_mode(0o640)).unwrap();
        }

        let summary = normalize_file(&basic_config(), &input, &output).unwrap();

        assert_eq!(summary.written, 1);
        assert!(summary.skipped.is_empty());
        let rows = read_normalized(&output).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].incident_id, "A1");
        assert!(!std::fs::read_to_string(&output)
            .unwrap()
            .contains("be-replaced"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&output).unwrap().permissions().mode() & 0o777,
                0o640
            );
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn normalizing_through_output_symlink_updates_its_target() {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("input.csv");
        let target = tmp.path().join("target.csv");
        let output = tmp.path().join("output.csv");
        let original = "ID,WHEN,TYPE\nA1,2026-01-01,TEST\n";
        std::fs::write(&input, original).unwrap();
        std::fs::write(&target, "stale output\n").unwrap();
        create_file_symlink(&target, &output);

        let summary = normalize_file(&basic_config(), &input, &output).unwrap();

        assert_eq!(summary.written, 1);
        assert!(summary.skipped.is_empty());
        assert!(std::fs::symlink_metadata(&output)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_to_string(&input).unwrap(), original);
        let rows = read_normalized(&target).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].incident_id, "A1");
        assert_eq!(
            std::fs::read_to_string(&output).unwrap(),
            std::fs::read_to_string(&target).unwrap()
        );
    }
}
