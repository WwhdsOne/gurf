use crate::{File, Finding};

pub(super) fn check(f: &File<'_>, out: &mut Vec<Finding>, test: bool) {
    crate::extra_vet::printf_calls(f, |call, a, b, _| {
        if a == b
            || (f.text(b) == ")"
                && f.pair(b).is_some_and(|p| {
                    p > a
                        && super::ident(f.text(p - 1))
                        && (a..p).all(|i| super::ident(f.text(i)) || f.text(i) == ".")
                }))
        {
            out.push(f.finding(call,"SA1006","printf-style function with dynamic format string and no further arguments should use print-style function instead"));
        }
    });
    let mut example_end = 0;
    for (i, t) in f.tokens.iter().enumerate() {
        match t.text {
            "func" if test && f.text(i + 1).starts_with("Example") => {
                example_end = crate::gocritic::body(f, i + 2, true)
                    .and_then(|j| f.pair(j))
                    .unwrap_or(0);
            }
            "." if i > 0
                && f.text(i + 1) == "("
                && crate::gocritic::identical_assertion(f, i - 1) == Some(true) =>
            {
                let ty = super::raw(f, i + 2, f.pair(i + 1).unwrap());
                out.push(f.finding(
                    i - 1,
                    "S1040",
                    format!(
                        "type assertion to the same type: {} already has type {ty}",
                        f.text(i - 1)
                    ),
                ));
            }
            "if" if i >= example_end
                && let Some(open) = crate::gocritic::body(f, i + 1, true)
                && let Some(end) = f.pair(open) =>
            {
                if f.text(end + 1) == "else" {
                    if f.text(end + 2) != "{" || f.text(end + 3) != "}" {
                        continue;
                    }
                    out.push(f.finding(end + 2, "SA9003", "empty branch"));
                }
                if end == open + 1 {
                    out.push(f.finding(i, "SA9003", "empty branch"));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnostics_preserve_positions_and_exclude_shadowed_values() {
        let f = File::parse(
            r#"package demo
import ("io"; "fmt"; "os")
func f(msg string, r io.Reader) {
    _ = r.(io.Reader)
    _ = r.(io.Closer)
    if msg!="" { /* to do */ }
    if msg!="" { } else { return }
    fmt.Printf(msg)
    fmt.Fprintf(os.Stdout,msg)
    fmt.Printf("message: "+msg)
    fmt.Printf("message: "+err.Error())
    fmt.Printf("%s",msg)
    fmt.Printf(err.Error())
    fmt:=custom
    fmt.Printf(msg)
}
"#,
        )
        .unwrap();
        let mut out = vec![];
        check(&f, &mut out, false);
        let mut rows: Vec<_> = out.iter().map(|d| (d.line, d.column, d.code)).collect();
        rows.sort();
        assert_eq!(
            rows,
            [
                (4, 9, "S1040"),
                (6, 5, "SA9003"),
                (8, 5, "SA1006"),
                (9, 5, "SA1006"),
                (13, 5, "SA1006")
            ]
        );
    }
}
