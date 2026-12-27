use crate::{File, Finding, tags};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

#[test]
fn multiline_types_and_qualified_names() {
    let file = File::parse("package p\nimport string \"net/http\"\ntype T struct {\n M map\n [string]int `validate:\"dive,dive\"`\n C chan\n string `binding:\"required_if=Role\"`\n H string.Header `validate:\"dive\"`\n}").unwrap();
    let mut found = Vec::new();
    check(&file, &mut found);
    assert_eq!(
        found.iter().map(|f| (f.code, f.line)).collect::<Vec<_>>(),
        [("V001", 5), ("V002", 7)]
    );
}

// validator's splitParamsRegex uses Go's ASCII whitespace definition.
static PARAM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"'[^']*'|[^\t\n\f\r ]+").unwrap());

pub fn check(file: &File<'_>, out: &mut Vec<Finding>) {
    for (name, ty, tag) in file.fields() {
        for key in ["validate", "binding"] {
            if let Some(rules) = tags::value(file.text(tag), key) {
                check_rules(file, ty, &rules, |code, msg| {
                    out.push(file.finding(
                        tag,
                        code,
                        format!("{msg} ({}, {key})", file.text(name)),
                    ));
                });
            }
        }
    }
}

fn check_rules(
    file: &File<'_>,
    ty: usize,
    rules: &str,
    mut report: impl FnMut(&'static str, &str),
) {
    let mut current = ty;
    let mut previous = "";
    let mut map_key = file.tokens.len();
    let mut map_value = file.tokens.len();
    for rule in rules.split(',') {
        match rule {
            "dive" => {
                while matches!(file.text(current), "*" | "(") {
                    current += 1;
                }
                map_key = file.tokens.len();
                match file.text(current) {
                    "map" => {
                        map_key = current + 2;
                        current = file
                            .pair(current + 1)
                            .map_or(file.tokens.len(), |end| end + 1);
                    }
                    "[" => current = file.pair(current).map_or(file.tokens.len(), |end| end + 1),
                    other => {
                        if scalar(other) && file.text(current + 1) != "." {
                            report("V001", "dive needs an array, slice or map");
                        }
                        current = file.tokens.len();
                    }
                }
            }
            "keys" => {
                // User-defined aliases can expand to dive.
                if matches!(
                    previous,
                    "" | "required" | "omitempty" | "omitnil" | "endkeys"
                ) || previous.contains('=')
                {
                    report("V004", "keys must immediately follow dive");
                }
                map_value = current;
                current = map_key;
            }
            "endkeys" => current = map_value,
            _ => {
                for (code, message) in rule.split('|').filter_map(condition_error) {
                    report(code, &message);
                }
            }
        }
        previous = rule;
    }
}

fn condition_error(rule: &str) -> Option<(&'static str, String)> {
    let (name, args) = rule.split_once('=')?;
    if !matches!(
        name,
        "required_if" | "excluded_if" | "required_unless" | "excluded_unless" | "skip_unless"
    ) {
        return None;
    }
    let args = args.replace("0x2C", ",").replace("0x7C", "|");
    let words: Vec<_> = PARAM.find_iter(&args).map(|p| p.as_str()).collect();
    if !words.len().is_multiple_of(2) {
        return Some(("V002", format!("{name} expects field/value pairs")));
    }
    if name == "required_if" {
        let mut seen = HashSet::new();
        for word in words.iter().step_by(2) {
            let field = word.replace('\'', "");
            if !seen.insert(field.clone()) {
                return Some((
                    "V003",
                    format!("required_if repeats field {}", field.escape_debug()),
                ));
            }
        }
    }
    None
}

fn scalar(ty: &str) -> bool {
    [
        "bool",
        "string",
        "byte",
        "rune",
        "int",
        "int8",
        "int16",
        "int32",
        "int64",
        "uint",
        "uint8",
        "uint16",
        "uint32",
        "uint64",
        "uintptr",
        "float32",
        "float64",
        "complex64",
        "complex128",
    ]
    .contains(&ty)
}
