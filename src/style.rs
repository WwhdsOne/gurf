use crate::{File, Finding, tags};

pub fn check(file: &File<'_>, out: &mut Vec<Finding>) {
    scan(file, out, false, false, &[]);
}

pub fn check_for_run(
    file: &File<'_>,
    out: &mut Vec<Finding>,
    confidence: f64,
    extra: &[serde_json::Value],
) {
    scan(file, out, true, confidence <= 0.6, extra);
}

fn scan(
    file: &File<'_>,
    out: &mut Vec<Finding>,
    run: bool,
    capitals: bool,
    extra: &[serde_json::Value],
) {
    for (i, token) in file.tokens.iter().enumerate() {
        match token.text {
            "+=" | "-=" if file.text(i + 1) == "1" => {
                if file.tokens.get(i + 2).is_some_and(|next| {
                    next.line == file.tokens[i + 1].line && !matches!(next.text, ";" | "}" | "{")
                }) {
                    continue;
                }
                if let Some(start) = assignment_start(file, i) {
                    let op = if token.text == "+=" { "++" } else { "--" };
                    out.push(file.finding(
                        start,
                        "STYLE001",
                        if run {
                            let lhs = file.src[file.tokens[start].start..token.start].trim_end();
                            format!("should replace {lhs} {} 1 with {lhs}{op}", token.text)
                        } else {
                            format!("replace {} 1 with {op}", token.text)
                        },
                    ));
                }
            }
            "_" if i > 0
                && file.text(i - 1) == ","
                && matches!(file.text(i + 1), ":=" | "=")
                && file.text(i + 2) == "range" =>
            {
                let msg = if run {
                    let start = (0..i)
                        .rev()
                        .find(|&j| file.text(j) == "for")
                        .map_or(i - 1, |j| j + 1);
                    let key =
                        file.src[file.tokens[start].start..file.tokens[i - 1].start].trim_end();
                    format!(
                        "should omit 2nd value from range; this loop is equivalent to `for {key} {} range ...`",
                        file.text(i + 1)
                    )
                } else {
                    "omit the blank second value in range".into()
                };
                out.push(file.finding(i, "STYLE002", msg));
            }
            pkg if file.text(i + 1) == "."
                && file.text(i + 3) == "("
                && (i == 0 || file.text(i - 1) != ".")
                && (matches!(
                    (token.text, file.text(i + 2)),
                    ("fmt", "Errorf")
                        | (
                            "errors",
                            "New" | "Errorf" | "Wrap" | "Wrapf" | "WithMessage" | "WithMessagef"
                        )
                ) || extra.iter().any(|x| {
                    x.as_str().and_then(|s| s.trim().split_once('.'))
                        == Some((pkg, file.text(i + 2)))
                })) =>
            {
                if let Some(arg) = message_arg(file, i + 3, capitals) {
                    out.push(file.finding(
                        arg,
                        "STYLE003",
                        if run {
                            "error strings should not be capitalized or end with punctuation or a newline"
                        } else {
                            "error strings should not end with punctuation or a newline"
                        },
                    ));
                }
            }
            _ => {}
        }
    }
}

// Revive points to the complete left side, including selectors, indices and dereferences.
fn assignment_start(file: &File<'_>, op: usize) -> Option<usize> {
    let mut start = op.checked_sub(1)?;
    loop {
        if matches!(file.text(start), ")" | "]" | "}") {
            start = file.pair(start)?;
        }
        if start == 0 {
            break;
        }
        let prev = file.tokens[start - 1];
        if matches!(prev.text, ";" | "{" | ":" | "if" | "for" | "switch")
            || (prev.line < file.tokens[start].line && !matches!(prev.text, "." | "*"))
        {
            break;
        }
        if prev.text == "," {
            return None;
        }
        start -= 1;
    }
    Some(start)
}

// Revive uses the first argument if it is a string literal, otherwise tries the second.
fn message_arg(file: &File<'_>, open: usize, capitals: bool) -> Option<usize> {
    let end = file.pair(open)?;
    let mut start = open + 1;
    for _ in 0..2 {
        if start >= end {
            break;
        }
        let mut i = start;
        while i < end && file.text(i) != "," {
            i = file.pair(i).unwrap_or(i) + 1;
        }
        let raw = file.text(start);
        if i == start + 1 && raw.starts_with(['"', '`']) {
            let body = raw.get(1..raw.len() - 1)?;
            let decoded;
            let message = if raw.starts_with('`') {
                body.trim_end_matches('\r')
            } else {
                decoded = tags::unescape(body)?;
                &decoded
            };
            let mut chars = message.chars();
            // Revive uses lower confidence for capitalization and permits initialisms.
            let capitalized = capitals
                && chars.next().is_some_and(char::is_uppercase)
                && !chars
                    .take_while(|c| !c.is_whitespace())
                    .any(|c| c.is_uppercase() || c.is_numeric());
            return (capitalized || message.ends_with(['.', '!', ':', '\n'])).then_some(start);
        }
        start = i + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn findings(src: &str) -> Vec<(&'static str, usize, usize)> {
        let file = File::parse(src).unwrap();
        let mut out = Vec::new();
        check(&file, &mut out);
        out.into_iter()
            .map(|f| (f.code, f.line, f.column))
            .collect()
    }

    #[test]
    fn only_standalone_integer_one() {
        let src = "  a[f(i, j)].N += 1\n(*p).n -= 1; x += 1 + y\nx += (1)\nx -= 1.0\ny += 1e2\nfor ; x > 0; x -= 1 {}";
        assert_eq!(
            findings(src),
            [("STYLE001", 1, 3), ("STYLE001", 2, 1), ("STYLE001", 6, 14)]
        );
    }

    #[test]
    fn range_points_to_the_redundant_underscore() {
        let src = "for i, _ := range xs {}\nfor a.k, _ = range xs {}\nfor _, v := range xs {}\nfor _ = range xs {}";
        assert_eq!(findings(src), [("STYLE002", 1, 8), ("STYLE002", 2, 10)]);
    }

    #[test]
    fn error_messages_at_confidence_point_eight() {
        let src = r#"errors.New("bad.")
fmt.Errorf("bad\n", n)
errors.Wrap(read(a, b), `bad!`)
errors.WithMessage(err, "bad\x3a")
errors.Errorf("Capitalized")
fmt.Errorf("ok", "bad!")
fmt.Errorf("bad!" + more)
fmt.Errorf("literal\\n")
other.errors.New("bad.")
errors.New(`raw\n`)"#;
        assert_eq!(
            findings(src),
            [
                ("STYLE003", 1, 12),
                ("STYLE003", 2, 12),
                ("STYLE003", 3, 25),
                ("STYLE003", 4, 25),
            ]
        );
    }
}
