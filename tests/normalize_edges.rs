use blotter::config::MappingConfig;
use blotter::normalize::{normalize_file, read_normalized};
use blotter::schema::SCHEMA_FIELDS;

fn full_config() -> MappingConfig {
    toml::from_str(
        r#"
source_city = "Testville"
datetime_format = "%Y-%m-%d"
[columns]
incident_id = "ID"
datetime = "WHEN"
category = "TYPE"
description = "DESC"
latitude = "LAT"
longitude = "LON"
district_or_neighborhood = "DIST"
source_url = "URL"
[categories]
LARCENY = "theft"
"#,
    )
    .unwrap()
}

#[test]
fn mixed_rows_are_normalized_trimmed_or_skipped_independently() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("input.csv");
    let output = tmp.path().join("output.csv");
    std::fs::write(
        &input,
        concat!(
            "ID,WHEN,TYPE,DESC,LAT,LON,DIST,URL\n",
            " A1 ,2026-01-02, LARCENY ,\"  hello, world  \", 42.5 , -71.25 , North , https://example.invalid/A1 \n",
            "A2,2026-01-03,UNKNOWN,,,,,\n",
            ",2026-01-04,LARCENY,ignored,,,,\n",
            "A4,not-a-date,LARCENY,ignored,,,,\n",
            "A5,2026-01-06,LARCENY,ignored,NaN,-71.2,,\n",
            "A6,2026-01-07,LARCENY,ignored,42.5,inf,,\n"
        ),
    )
    .unwrap();

    let summary = normalize_file(&full_config(), &input, &output).unwrap();

    assert_eq!(summary.written, 2);
    assert_eq!(
        summary
            .skipped
            .iter()
            .map(|(row, _)| *row)
            .collect::<Vec<_>>(),
        vec![3, 4, 5, 6]
    );
    for (index, expected) in [
        "missing incident_id",
        "does not match format",
        "invalid latitude",
        "invalid longitude",
    ]
    .into_iter()
    .enumerate()
    {
        assert!(
            summary.skipped[index].1.contains(expected),
            "unexpected skip reason: {}",
            summary.skipped[index].1
        );
    }

    let rows = read_normalized(&output).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].incident_id, "A1");
    assert_eq!(rows[0].datetime, "2026-01-02T00:00:00");
    assert_eq!(rows[0].category, "theft");
    assert_eq!(rows[0].description, "hello, world");
    assert_eq!(rows[0].latitude, Some(42.5));
    assert_eq!(rows[0].longitude, Some(-71.25));
    assert_eq!(rows[0].district_or_neighborhood.as_deref(), Some("North"));
    assert_eq!(
        rows[0].source_url.as_deref(),
        Some("https://example.invalid/A1")
    );
    assert_eq!(rows[1].incident_id, "A2");
    assert_eq!(rows[1].category, "other");
    assert_eq!(rows[1].description, "");
    assert_eq!(rows[1].latitude, None);
    assert_eq!(rows[1].longitude, None);
    assert_eq!(rows[1].district_or_neighborhood, None);
    assert_eq!(rows[1].source_url, None);
}

#[test]
fn missing_required_or_optional_columns_fail_before_output_is_created() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("input.csv");
    std::fs::write(&input, "ID,WHEN,TYPE\nA1,2026-01-02,LARCENY\n").unwrap();

    for (index, columns, missing) in [
        (0, "category = \"MISSING\"", "MISSING"),
        (1, "category = \"TYPE\"\nlatitude = \"LAT\"", "LAT"),
    ] {
        let cfg: MappingConfig = toml::from_str(&format!(
            r#"
source_city = "Testville"
datetime_format = "%Y-%m-%d"
[columns]
incident_id = "ID"
datetime = "WHEN"
{columns}
"#
        ))
        .unwrap();
        let output = tmp.path().join(format!("output-{index}.csv"));

        let err = normalize_file(&cfg, &input, &output)
            .err()
            .expect("a missing mapped column should fail");

        assert_eq!(
            err.to_string(),
            format!("input CSV has no column {missing:?}")
        );
        assert!(!output.exists());
    }
}

#[test]
fn malformed_csv_records_are_skipped_and_later_rows_are_processed() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("input.csv");
    let output = tmp.path().join("output.csv");
    std::fs::write(
        &input,
        concat!(
            "ID,WHEN,TYPE,DESC,LAT,LON,DIST,URL\n",
            "A1,2026-01-02,LARCENY,,,,,\n",
            "BROKEN,2026-01-03\n",
            "A3,2026-01-04,LARCENY,,,,,\n"
        ),
    )
    .unwrap();

    let summary = normalize_file(&full_config(), &input, &output).unwrap();

    assert_eq!(summary.written, 2);
    assert_eq!(summary.skipped.len(), 1);
    assert_eq!(summary.skipped[0].0, 2);
    assert!(summary.skipped[0].1.contains("CSV parse error"));
    let ids = read_normalized(&output)
        .unwrap()
        .into_iter()
        .map(|row| row.incident_id)
        .collect::<Vec<_>>();
    assert_eq!(ids, ["A1", "A3"]);
}

#[test]
fn empty_input_creates_parent_directories_and_a_schema_only_csv() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("input.csv");
    let output = tmp.path().join("nested").join("deeper").join("output.csv");
    std::fs::write(&input, "ID,WHEN,TYPE,DESC,LAT,LON,DIST,URL\n").unwrap();

    let summary = normalize_file(&full_config(), &input, &output).unwrap();

    assert_eq!(summary.written, 0);
    assert!(summary.skipped.is_empty());
    let mut reader = csv::Reader::from_path(&output).unwrap();
    assert_eq!(
        reader.headers().unwrap().iter().collect::<Vec<_>>(),
        SCHEMA_FIELDS.to_vec()
    );
    assert!(read_normalized(&output).unwrap().is_empty());
}
