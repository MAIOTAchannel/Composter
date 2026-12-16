//! Optional parse-only telemetry. Run without a server, console, or stored verdicts.
use super::{check, check_validation};
use std::{fs, io::Write};

fn result(parsed: bool) -> &'static str {
    if parsed { "parsed" } else { "rejected" }
}

#[test]
fn compare_registered_and_validation_syntax() {
    let missing = "compute default integer 1";
    assert!(check_validation(missing).is_ok());
    assert!(check(missing).is_err());
    let Some(input) = std::env::var_os("COMPOSTER_SYNTAX_LINES") else {
        return;
    };
    let output = std::env::var_os("COMPOSTER_SYNTAX_RESULTS").expect("set COMPOSTER_SYNTAX_RESULTS");
    let cases = fs::read_to_string(input).unwrap();
    assert!(!cases.is_empty());
    let mut report = String::from("input\tvalidation_mcs\tregistered_mcs\n");
    for line in cases.lines() {
        assert!(!line.is_empty() && !line.contains(['\r', '\t']));
        report.push_str(line);
        report.push('\t');
        report.push_str(result(check_validation(line).is_ok()));
        report.push('\t');
        report.push_str(result(check(line).is_ok()));
        report.push('\n');
    }
    fs::File::create_new(output)
        .unwrap()
        .write_all(report.as_bytes())
        .unwrap();
}
