use blotter::config::{parse_datetime, MappingConfig};
use blotter::schema::NormalizedIncident;

const VALID_CONFIG: &str = r#"
source_city = "Testville"
datetime_format = "%Y-%m-%d"
[columns]
incident_id = "ID"
datetime = "WHEN"
category = "TYPE"
description = "DETAILS"
[categories]
" LARCENY " = "theft"
SHOPLIFTING = "theft"
"#;

fn incident() -> NormalizedIncident {
    NormalizedIncident {
        incident_id: "A-1".to_string(),
        datetime: "2026-03-14T21:47:09".to_string(),
        category: "theft".to_string(),
        description: "A description".to_string(),
        latitude: Some(42.3601),
        longitude: Some(-71.0589),
        district_or_neighborhood: Some("Northloop".to_string()),
        source_city: "Testville".to_string(),
        source_url: Some("https://example.invalid/incidents/A-1".to_string()),
    }
}

#[test]
fn load_reads_optional_columns_and_remaps_categories_consistently() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("mapping.toml");
    std::fs::write(&path, VALID_CONFIG).unwrap();

    let cfg = MappingConfig::load(&path).unwrap();

    assert_eq!(cfg.source_city, "Testville");
    assert_eq!(cfg.columns.description.as_deref(), Some("DETAILS"));
    assert_eq!(cfg.columns.latitude, None);
    assert_eq!(cfg.remap_category("  lArCeNy\n"), "theft");
    assert_eq!(cfg.remap_category("SHOPLIFTING"), "theft");
    assert_eq!(cfg.remap_category("unlisted"), "other");
    assert_eq!(cfg.remap_category("  "), "other");
}

#[test]
fn validation_rejects_blank_metadata_and_nonstandard_categories() {
    let cases = [
        ("  ", "%Y-%m-%d", "theft", "source_city must not be empty"),
        (
            "Testville",
            " \t ",
            "theft",
            "datetime_format must not be empty",
        ),
        ("Testville", "%Y-%m-%d", "THEFT", "not a standard category"),
    ];

    for (source_city, datetime_format, mapped, expected) in cases {
        let text = format!(
            r#"
source_city = {source_city:?}
datetime_format = {datetime_format:?}
[columns]
incident_id = "ID"
datetime = "WHEN"
category = "TYPE"
[categories]
RAW = {mapped:?}
"#
        );
        let cfg: MappingConfig = toml::from_str(&text).unwrap();
        let err = cfg.validate().unwrap_err();
        assert!(
            err.to_string().contains(expected),
            "expected {expected:?}, got {err:#}"
        );
    }
}

#[test]
fn load_reports_the_path_when_a_config_cannot_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("missing-mapping.toml");

    let err = MappingConfig::load(&path).unwrap_err();
    let message = format!("{err:#}");

    assert!(message.contains("reading mapping config"), "{message}");
    assert!(message.contains("missing-mapping.toml"), "{message}");
}

#[test]
fn parse_datetime_trims_input_and_preserves_seconds() {
    let parsed = parse_datetime(" \t2026-02-28 23:59:58\n", "%Y-%m-%d %H:%M:%S").unwrap();
    assert_eq!(parsed, "2026-02-28T23:59:58");
}

#[test]
fn normalized_incident_json_round_trip_preserves_every_field() {
    let original = incident();
    let json = serde_json::to_string(&original).unwrap();
    let decoded: NormalizedIncident = serde_json::from_str(&json).unwrap();

    assert_eq!(decoded, original);
}

#[test]
fn absent_optional_json_fields_default_to_none_and_are_omitted_when_serialized() {
    let mut original = incident();
    original.latitude = None;
    original.longitude = None;
    original.district_or_neighborhood = None;
    original.source_url = None;

    let value = serde_json::to_value(&original).unwrap();
    for field in [
        "latitude",
        "longitude",
        "district_or_neighborhood",
        "source_url",
    ] {
        assert!(value.get(field).is_none(), "{field} should be omitted");
    }

    let decoded: NormalizedIncident = serde_json::from_value(serde_json::json!({
        "incident_id": original.incident_id,
        "datetime": original.datetime,
        "category": original.category,
        "description": original.description,
        "source_city": original.source_city
    }))
    .unwrap();
    assert_eq!(decoded, original);
}
