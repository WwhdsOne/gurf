//! Check Go lint suppression comments and their use.
use crate::{File, Finding};
use regex::Regex;
use serde_json::Value;
use std::{collections::BTreeSet, sync::LazyLock};

static DIRECTIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^//[ \t]*nolint(?::([ \t]*[\w-]+[ \t]*(?:,[ \t]*[\w-]+[ \t]*)*))?[ \t]*(//.*)?$")
        .unwrap()
});

fn quote(s: &str) -> String {
    if s.contains('`') || s.chars().any(|c| c.is_control() && c != '\t') {
        format!("{s:?}")
    } else {
        format!("`{s}`")
    }
}

pub fn check(
    file: &File<'_>,
    enabled: &BTreeSet<String>,
    settings: &Value,
    used: &[(usize, &str)],
    mut emit: impl FnMut(Finding, Option<&str>),
) {
    for comment in &file.nolints {
        let text = comment.text;
        let column = file.column(comment.start);
        let mut report = |message: String, expected: Option<&str>| {
            emit(
                Finding {
                    code: "NOLINTLINT",
                    line: comment.line,
                    column,
                    message,
                },
                expected,
            );
        };
        let trimmed = text[2..].trim_start();
        let spaced = trimmed.len() != text.len() - 2;
        let full = quote(text);
        if spaced {
            report(
                format!(
                    "directive {full} should be written without leading space as {}",
                    quote(&format!("//{trimmed}"))
                ),
                None,
            );
        }
        let name = trimmed
            .split(':')
            .next()
            .unwrap()
            .split("//")
            .next()
            .unwrap()
            .trim();
        let prefix = format!("//{}{name}", if spaced { " " } else { "" });
        let Some(parts) = DIRECTIVE.captures(text) else {
            report(
                format!(
                    "directive {full} should match `{prefix}[:<comma-separated-linters>] [// <explanation>]`"
                ),
                None,
            );
            continue;
        };
        let names = parts.get(1).map_or("", |p| p.as_str());
        let specific = !names.is_empty() && !names.starts_with("all");
        let names = names.split(',').map(str::trim);
        if !specific && settings["require-specific"] == true {
            report(
                format!(
                    "directive {full} should mention specific linter such as `{prefix}:my-linter`"
                ),
                None,
            );
        }
        if settings["allow-unused"] != true {
            for name in names.clone() {
                if specific && name != "typecheck" && !enabled.contains(name) {
                    continue;
                }
                if !used.iter().any(|&(idx, linter)| {
                    let group = &file.directives[idx];
                    (!specific || linter == name)
                        && (group.line..=group.end).contains(&comment.line)
                }) {
                    let suffix = if specific {
                        format!(" for linter {name:?}")
                    } else {
                        String::new()
                    };
                    report(
                        format!("directive {full} is unused{suffix}"),
                        Some(if specific { name } else { "" }),
                    );
                }
                if !specific {
                    break;
                }
            }
        }
        if settings["require-explanation"] == true
            && parts.get(2).is_none_or(|p| p.as_str().trim() == "//")
            && (!specific
                || names.into_iter().any(|name| {
                    !settings["allow-no-explanation"]
                        .as_array()
                        .is_some_and(|v| v.iter().any(|item| item == name))
                }))
        {
            let hint = text.trim_end().trim_end_matches("//").trim_end();
            report(
                format!(
                    "directive {full} should provide explanation such as `{hint} // this is why`"
                ),
                None,
            );
        }
    }
}
