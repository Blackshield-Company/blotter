use blotter::cli::{Cli, Commands};
use blotter::schema::SCHEMA_FIELDS;
use blotter::stats::{compute_stats, Stats};
use clap::{error::ErrorKind, Parser};
use std::path::PathBuf;
use std::process::Command;

#[test]
fn normalize_arguments_parse_into_their_named_paths() {
    let cli = Cli::try_parse_from([
        "blotter",
        "normalize",
        "--config",
        "city mapping.toml",
        "--input",
        "raw incidents.csv",
        "--output",
        "normalized.csv",
    ])
    .unwrap();

    match cli.command {
        Commands::Normalize(args) => {
            assert_eq!(args.config, PathBuf::from("city mapping.toml"));
            assert_eq!(args.input, PathBuf::from("raw incidents.csv"));
            assert_eq!(args.output, PathBuf::from("normalized.csv"));
        }
        _ => panic!("expected normalize command"),
    }
}

#[test]
fn stats_and_to_json_accept_positional_paths() {
    let stats = Cli::try_parse_from(["blotter", "stats", "incident data.csv"]).unwrap();
    match stats.command {
        Commands::Stats(args) => assert_eq!(args.input, PathBuf::from("incident data.csv")),
        _ => panic!("expected stats command"),
    }

    let to_json = Cli::try_parse_from(["blotter", "to-json", "incident data.csv"]).unwrap();
    match to_json.command {
        Commands::ToJson(args) => assert_eq!(args.input, PathBuf::from("incident data.csv")),
        _ => panic!("expected to-json command"),
    }
}

#[test]
fn clap_rejects_missing_subcommands_arguments_and_unknown_commands() {
    let no_command = Cli::try_parse_from(["blotter"])
        .err()
        .expect("a subcommand should be required");
    assert_eq!(
        no_command.kind(),
        ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    );

    let no_output = Cli::try_parse_from([
        "blotter",
        "normalize",
        "--config",
        "mapping.toml",
        "--input",
        "input.csv",
    ])
    .err()
    .expect("output should be required");
    assert_eq!(no_output.kind(), ErrorKind::MissingRequiredArgument);
    assert!(no_output.to_string().contains("--output <OUTPUT>"));

    let unknown = Cli::try_parse_from(["blotter", "unknown"])
        .err()
        .expect("unknown commands should fail");
    assert_eq!(unknown.kind(), ErrorKind::InvalidSubcommand);
}

fn section_rows(output: &str, title: &str) -> Vec<(String, usize)> {
    let heading = format!("\n{title}:\n");
    let section = output
        .split_once(heading.as_str())
        .unwrap_or_else(|| panic!("missing {title} section in {output}"))
        .1
        .split("\n\n")
        .next()
        .unwrap();
    section
        .lines()
        .map(|line| {
            let mut fields = line.split_whitespace();
            let count = fields
                .next_back()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or_else(|| panic!("missing count in {line:?}"));
            (fields.collect::<Vec<_>>().join(" "), count)
        })
        .collect()
}

#[test]
fn stats_cli_sorts_each_section_by_count_then_name() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("normalized.csv");
    let mut writer = csv::Writer::from_path(&input).unwrap();
    writer.write_record(SCHEMA_FIELDS).unwrap();
    for row in [
        [
            "A1",
            "2026-02-01T08:00:00",
            "assault",
            "",
            "",
            "",
            "Beta",
            "Testville",
            "",
        ],
        [
            "A2",
            "2026-01-01T08:00:00",
            "theft",
            "",
            "",
            "",
            "Alpha",
            "Testville",
            "",
        ],
        [
            "A3",
            "2026-01-02T08:00:00",
            "assault",
            "",
            "",
            "",
            "Beta",
            "Testville",
            "",
        ],
        [
            "A4",
            "not-a-date",
            "burglary",
            "",
            "",
            "",
            "",
            "Testville",
            "",
        ],
    ] {
        writer.write_record(row).unwrap();
    }
    writer.flush().unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_blotter"))
        .arg("stats")
        .arg(&input)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();

    assert_eq!(stdout.lines().next(), Some("total incidents: 4"));
    assert_eq!(
        section_rows(&stdout, "by category"),
        [
            ("assault".to_string(), 2),
            ("burglary".to_string(), 1),
            ("theft".to_string(), 1),
        ]
    );
    assert_eq!(
        section_rows(&stdout, "by month"),
        [
            ("2026-01".to_string(), 2),
            ("(unparseable)".to_string(), 1),
            ("2026-02".to_string(), 1),
        ]
    );
    assert_eq!(
        section_rows(&stdout, "by district"),
        [
            ("Beta".to_string(), 2),
            ("(unknown)".to_string(), 1),
            ("Alpha".to_string(), 1),
        ]
    );
}

#[test]
fn empty_stats_have_zero_total_and_empty_deterministic_json_sections() {
    let stats = compute_stats(&[]);

    assert_eq!(stats, Stats::default());
    assert_eq!(
        serde_json::to_string(&stats).unwrap(),
        r#"{"total":0,"by_category":{},"by_month":{},"by_district":{}}"#
    );
}
