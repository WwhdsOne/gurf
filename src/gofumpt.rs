use crate::File;
use serde_json::Value;

// gofmt and import regrouping run separately. Only report the first changed
// input line, matching golangci-lint's formatter diagnostic.
pub fn first_change(f: &File<'_>, settings: &Value) -> Option<usize> {
    let group = settings["extra-rules"] == true || settings["extra"]["group-params"] == true;
    let mut first = comment_change(f).unwrap_or(usize::MAX);
    let mut depth = 0usize;
    let mut last_function = None;
    let mut previous_decl = None;
    for (i, t) in f.tokens.iter().enumerate() {
        if t.line > first {
            break;
        }
        match t.text {
            "{" => depth += 1,
            "}" => depth = depth.saturating_sub(1),
            "func" => {
                if let Some((open, params, results)) = function(f, i) {
                    let close = f.pair(open)?;
                    let empty = close == open + 1 && gap(f, open, close).trim().is_empty();
                    if depth == 0 && params != i + 1 && f.tokens[close].line > t.line {
                        if last_function == Some(t.line - 1) {
                            first = first.min(t.line - 1);
                        }
                        last_function = Some(f.tokens[close].line);
                    }
                    for p in [Some(params), results].into_iter().flatten() {
                        let end = f.pair(p)?;
                        if !empty
                            && f.tokens[end].line > f.tokens[p].line
                            && f.tokens[end].line == f.tokens[open].line
                            && f.tokens[end - 1].line == f.tokens[end].line
                            && f.text(end - 1) != ","
                        {
                            first = first.min(f.tokens[end].line);
                        }
                        if group && let Some(n) = merge_params(f, p, end) {
                            first = first.min(n);
                        }
                        if let Some(n) = edge_blank(f, p, end) {
                            first = first.min(n);
                        }
                    }
                    if let Some(n) = edge_blank(f, open, close) {
                        first = first.min(n);
                    }
                }
            }
            "struct" | "interface" if f.text(i + 1) == "{" => {
                let end = f.pair(i + 1)?;
                if end == i + 2
                    && f.tokens[end].line > t.line
                    && gap(f, i + 1, end).trim().is_empty()
                {
                    first = first.min(t.line);
                } else if let Some(n) = edge_blank(f, i + 1, end) {
                    first = first.min(n);
                }
            }
            "var" | "const" | "type" => {
                if depth == 0 {
                    if previous_decl == Some((t.text, t.line - 1)) && f.text(i + 1) != "(" {
                        first = first.min(t.line - 1);
                    }
                    let directive = f.src[..t.start].lines().next_back().is_some_and(|s| {
                        s.starts_with("//") && s.contains(':') && !s.starts_with("// ")
                    });
                    previous_decl = (!directive).then_some((t.text, t.line));
                }
                if t.text == "var" && ((depth > 0 && untyped_var(f, i)) || single_group(f, i)) {
                    first = first.min(t.line);
                }
            }
            "if" if i > 0
                && f.text(i + 1) == "err"
                && f.text(i + 2) == "!="
                && f.text(i + 3) == "nil"
                && f.text(i + 4) == "{"
                && f.text(f.pair(i + 4)? + 1) != "else" =>
            {
                let prev = f.tokens[i - 1].line;
                if t.line > prev + 1 && gap(f, i - 1, i).trim().is_empty() && follows_err(f, i) {
                    first = first.min(prev + 1);
                }
            }
            "(" if i > 0 && redundant_parens(f, i) => first = first.min(t.line),
            ":=" | "=" if depth > 0 && split_assignment(f, i) => first = first.min(t.line),
            _ if t.text.starts_with('0') && is_octal(f, i) => first = first.min(t.line),
            _ => {}
        }
        if matches!(t.text, "if" | "for")
            && let Some(line) = single_statement_blank(f, i)
        {
            first = first.min(line);
        }
        if t.text == "{"
            && i > 0
            && composite(f, i)
            && let Some(n) = literal_layout(f, i, f.pair(i)?)
        {
            first = first.min(n);
        }
    }
    (first != usize::MAX).then_some(first)
}

fn redundant_parens(f: &File<'_>, open: usize) -> bool {
    let end = f.pair(open).unwrap();
    let name = f.text(open + 1);
    let simple = (end == open + 2 && (ident(name) || name.starts_with(['"', '\'', '`'])))
        || (end == open + 4 && ident(name) && f.text(open + 2) == "." && ident(f.text(open + 3)));
    simple
        && (matches!(f.text(open - 1), "=" | ":=" | "return" | "if" | "switch")
            || (open > 1
                && f.text(open - 1) == "("
                && ident(f.text(open - 2))
                && !matches!(f.text(open - 2), "func" | "type" | "const" | "var")))
        && !gap(f, open, end).contains('/')
}

// Only join an isolated value or call; keep binary expressions, multi-value
// assignments and a line split around a comment intact.
fn split_assignment(f: &File<'_>, i: usize) -> bool {
    let mut j = i + 1;
    if !ident(f.text(j)) || f.tokens[j].line == f.tokens[i].line || !gap(f, i, j).trim().is_empty()
    {
        return false;
    }
    if i > 1 && f.text(i - 2) == "var" {
        return false;
    }
    while f.text(j + 1) == "." && ident(f.text(j + 2)) {
        j += 2;
    }
    if f.text(j + 1) == "(" {
        j = f.pair(j + 1).unwrap();
    }
    f.tokens
        .get(j + 1)
        .is_some_and(|t| t.line > f.tokens[j].line || matches!(t.text, "}" | ";"))
}

fn follows_err(f: &File<'_>, i: usize) -> bool {
    let mut j = i - 1;
    while j > 0 {
        if matches!(f.text(j), ")" | "]" | "}") {
            j = f.pair(j).unwrap();
        }
        if j == 0 || f.tokens[j].line != f.tokens[j - 1].line || matches!(f.text(j), "{" | ";") {
            break;
        }
        if matches!(f.text(j), "=" | ":=") {
            return f.text(j - 1) == "err" && (j < 2 || !matches!(f.text(j - 2), "var" | "."));
        }
        j -= 1;
    }
    false
}

// For non-function blocks the formatter preserves spacing around multiple
// statements and after a condition that wraps onto another line.
fn single_statement_blank(f: &File<'_>, i: usize) -> Option<usize> {
    let mut open = i + 1;
    while f.text(open) != "{" {
        match f.text(open) {
            "(" | "[" => open = f.pair(open)? + 1,
            "" | "}" | "func" | "struct" | "interface" => return None,
            _ => open += 1,
        }
    }
    let close = f.pair(open)?;
    let line = edge_blank(f, open, close)?;
    if line == f.tokens[open].line + 1 && f.tokens[open].line != f.tokens[i].line {
        return None;
    }
    let mut j = open + 1;
    while j < close {
        if matches!(f.text(j), "(" | "[" | "{") {
            j = f.pair(j)?;
        }
        if f.text(j) == ";" || (j + 1 < close && f.tokens[j + 1].line > f.tokens[j].line) {
            return None;
        }
        j += 1;
    }
    Some(line)
}

fn gap<'a>(f: &File<'a>, left: usize, right: usize) -> &'a str {
    let token = f.tokens[left];
    &f.src[token.start + token.text.len()..f.tokens[right].start]
}

fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c == '_' || c.is_alphabetic())
}

fn is_octal(f: &File<'_>, i: usize) -> bool {
    let t = f.tokens[i];
    let left = &f.src[..t.start];
    if left.ends_with(['+', '-']) && left[..left.len() - 1].ends_with(['e', 'E', 'p', 'P']) {
        return false;
    }
    let boundary = |c: char| !c.is_alphanumeric() && !matches!(c, '.' | '_');
    t.text.len() > 1
        && t.text.bytes().all(|b| matches!(b, b'0'..=b'7' | b'_'))
        && f.src[..t.start].chars().next_back().is_none_or(boundary)
        && f.src[t.start + t.text.len()..]
            .chars()
            .next()
            .is_none_or(boundary)
}

fn untyped_var(f: &File<'_>, i: usize) -> bool {
    let mut j = i + 1;
    while ident(f.text(j)) && f.text(j + 1) == "," {
        j += 2;
    }
    ident(f.text(j)) && f.text(j + 1) == "="
}

fn single_group(f: &File<'_>, i: usize) -> bool {
    if f.text(i + 1) != "(" {
        return false;
    }
    let end = f.pair(i + 1).unwrap();
    if f.src[..f.tokens[i].start]
        .trim_end_matches([' ', '\t'])
        .lines()
        .next_back()
        .is_some_and(|s| s.trim_start().starts_with("//") || s.trim_end().ends_with("*/"))
    {
        return false;
    }
    end > i + 2
        && (i + 2..end).all(|j| f.tokens[j].line == f.tokens[i + 2].line && f.text(j) != ";")
}

// Match signatures with a body. Skip grouped receiver and type parameters.
fn function(f: &File<'_>, i: usize) -> Option<(usize, usize, Option<usize>)> {
    let mut p = i + 1;
    if f.text(p) == "(" {
        let name = f.pair(p)? + 1;
        if ident(f.text(name)) && f.text(name + 1) == "(" {
            p = name;
        }
    }
    if ident(f.text(p)) {
        p += 1;
    }
    if f.text(p) == "[" {
        p = f.pair(p)? + 1;
    }
    if f.text(p) != "(" {
        return None;
    }
    let mut j = f.pair(p)? + 1;
    let results = (f.text(j) == "(").then_some(j);
    if results.is_some() {
        j = f.pair(j)? + 1;
    }
    while f.text(j) != "{" {
        if f.tokens.get(j)?.line > f.tokens[j - 1].line {
            return None;
        }
        match f.text(j) {
            "[" => j = f.pair(j)? + 1,
            "func" if f.text(j + 1) == "(" => j = f.pair(j + 1)? + 1,
            "struct" | "interface" if f.text(j + 1) == "{" => j = f.pair(j + 1)? + 1,
            "*" | "." => j += 1,
            s if ident(s) && !matches!(s, "func" | "if" | "for" | "switch") => j += 1,
            _ => return None,
        }
    }
    Some((j, p, results))
}

fn merge_params(f: &File<'_>, open: usize, end: usize) -> Option<usize> {
    let mut prev = None;
    let mut start = open + 1;
    let mut i = start;
    while i <= end {
        if i == end || f.text(i) == "," {
            if i > start + 1
                && ident(f.text(start))
                && f.text(start + 1) != "."
                && !(f.text(start + 1) == "[" && f.pair(start + 1) == Some(i - 1))
                && !matches!(
                    f.text(start),
                    "func" | "map" | "chan" | "struct" | "interface"
                )
            {
                let ty = f.src[f.tokens[start + 1].start..f.tokens[i].start].trim();
                let line = f.tokens[start].line;
                if prev == Some((line, ty)) {
                    return Some(line);
                }
                prev = Some((line, ty));
            }
            start = i + 1;
        } else if matches!(f.text(i), "(" | "[" | "{") {
            i = f.pair(i)?;
        }
        i += 1;
    }
    None
}

fn edge_blank(f: &File<'_>, open: usize, close: usize) -> Option<usize> {
    let first = f.tokens[open].line;
    let last = f.tokens[close].line;
    if last <= first + 1 {
        return None;
    }
    if f.tokens[open + 1].line > first + 1
        && gap(f, open, open + 1)
            .lines()
            .nth(1)
            .is_some_and(|s| s.trim().is_empty())
    {
        return Some(first + 1);
    }
    if f.tokens[close - 1].line + 1 < last
        && gap(f, close - 1, close)
            .rsplit_once('\n')
            .and_then(|(s, _)| s.rsplit_once('\n'))
            .is_some_and(|(_, s)| s.trim().is_empty())
    {
        return Some(last - 1);
    }
    None
}

fn composite(f: &File<'_>, open: usize) -> bool {
    if matches!(f.text(open - 1), "," | "{") && f.text(f.pair(open).unwrap() + 1) == "," {
        return true;
    }
    if f.text(open - 1) == "}"
        && let Some(j) = f.pair(open - 1)
        && j > 0
        && matches!(f.text(j - 1), "struct" | "interface")
    {
        return true;
    }
    if open < 2 || !ident(f.text(open - 1)) {
        return false;
    }
    let ty = if open >= 4 && f.text(open - 2) == "." {
        open - 3
    } else {
        open - 1
    };
    if ty >= 2 && f.text(ty - 1) == "*" && f.text(ty - 2) == "]" {
        return true;
    }
    matches!(
        f.text(ty - 1),
        "=" | ":=" | "return" | "]" | "&" | "(" | "," | ":"
    )
}

fn literal_layout(f: &File<'_>, open: usize, end: usize) -> Option<usize> {
    let first = f.tokens[open].line;
    let last = f.tokens[end].line;
    if first == last || end == open + 1 {
        return None;
    }
    let leading = f.tokens[open + 1].line;
    if leading > first + 1 && gap(f, open, open + 1).trim().is_empty() {
        return Some(first + 1);
    }
    let mut j = open + 1;
    let mut separate = leading > first || f.tokens[end - 1].line < last;
    let mut split = false;
    let mut joined = None;
    while j < end {
        if f.text(j) == "," && j + 1 < end {
            if f.tokens[j + 1].line > f.tokens[j].line {
                split = true;
                separate = true;
            } else if f.text(j - 1) == "}" && f.text(j + 1) == "{" {
                joined.get_or_insert(f.tokens[j].line);
            }
        }
        if matches!(f.text(j), "(" | "[" | "{") {
            j = f.pair(j)?;
        }
        j += 1;
    }
    if separate && leading == first {
        Some(first)
    } else if split && joined.is_some() {
        joined
    } else if separate && f.tokens[end - 1].line == last {
        Some(last)
    } else {
        None
    }
}

// Tokens already contain every quoted literal. Gaps can hold whitespace,
// comments, or both. A directive or commented-out code protects the group.
fn comment_change(f: &File<'_>) -> Option<usize> {
    let mut start = 0;
    let mut line = 1;
    for j in 0..=f.tokens.len() {
        let end = f.tokens.get(j).map_or(f.src.len(), |t| t.start);
        let gap = &f.src[start..end];
        if gap.contains("//") && !gap.contains("/*") {
            let mut first = None;
            let mut skip = false;
            for (n, raw) in gap.lines().enumerate() {
                let text = raw.trim_start().strip_prefix("//");
                if text.is_none() || (n == 1 && start != 0) {
                    if !skip && first.is_some() {
                        return first;
                    }
                    first = None;
                    skip = false;
                }
                let Some(s) = text else {
                    continue;
                };
                skip |= preserve_comment(s);
                if !s.starts_with(char::is_whitespace) {
                    first.get_or_insert(line + n);
                }
            }
            if !skip && first.is_some() {
                return first;
            }
        }
        if let Some(t) = f.tokens.get(j) {
            start = t.start + t.text.len();
            line = t.line
                + if t.text.starts_with('`') {
                    t.text.matches('\n').count()
                } else {
                    0
                };
        }
    }
    None
}

fn preserve_comment(s: &str) -> bool {
    if !s.starts_with(|c: char| c.is_alphanumeric() || c.is_whitespace()) {
        return true;
    }
    if s.split_once(':').is_some_and(|(k, r)| {
        !k.is_empty()
            && k.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && r.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
    }) {
        return true;
    }
    if [
        "export ",
        "extern ",
        "line ",
        "nolint",
        "noinspection",
        "NOSONAR",
        "sys ",
        "sysnb ",
    ]
    .iter()
    .any(|p| s.starts_with(p))
    {
        return true;
    }
    let text = s.trim();
    if text
        .split_once(['+', '-', '*', '/', '%', '&', '|', '^', '<', '>', '='])
        .is_some_and(|(lhs, rhs)| {
            ident(lhs)
                && !lhs.trim_end().contains(char::is_whitespace)
                && !rhs.trim_start().contains(char::is_whitespace)
        })
    {
        return true;
    }
    matches!(text, "return" | "continue" | "break" | "fallthrough")
        || text.contains(":=")
        || text.contains(" = ")
        || text.ends_with(['{', '}', ')', ';'])
        || text.starts_with("return ")
        || text.starts_with("usr/bin/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn first(src: &str) -> Option<usize> {
        first_change(&File::parse(src).unwrap(), &Value::Null)
    }

    #[test]
    fn literals_and_local_declarations() {
        assert_eq!(first("package p\nvar x = 0755\n"), Some(2));
        assert_eq!(first("package p\nfunc f() {\n var x, y = f()\n}"), Some(3));
        assert_eq!(first("package p\nvar (\n x = 0\n)"), Some(2));
        assert_eq!(
            first(
                "package p\nvar x = 0o755\n\nfunc f() {\n var y int = 1\n z := 0.002 + 01.5 + 0x000\n}"
            ),
            None
        );
        assert_eq!(first("package p\nvar (\n x = 0\n y = 32\n)"), None);
    }

    #[test]
    fn comments_exclude_directives_and_code() {
        assert_eq!(
            first(
                "package p\n//go:generate cmd\n//directive group\n\n//fmt.Println(x)\n//x := 1\n\n//数据权限\n"
            ),
            Some(8)
        );
        assert_eq!(
            first("package p\nvar s = `//example\n//other`\n\n//nolint\n"),
            None
        );
        assert_eq!(first("package p\nvar s = true //text"), Some(2));
    }

    #[test]
    fn braces_and_outer_declarations() {
        assert_eq!(first("package p\ntype T struct {\n}"), Some(2));
        assert_eq!(first("package p\nfunc f(){\n\n println()\n}"), Some(3));
        assert_eq!(first("package p\nfunc f(){\n println()\n\n}"), Some(4));
        assert_eq!(
            first("package p\nfunc f(){\n println()\n}\nfunc g(){\n println()\n}"),
            Some(4)
        );
        assert_eq!(first("package p\nvar x = []int{1,\n 2,\n}"), Some(2));
        assert_eq!(
            first("package p\nfunc f(){\n if a &&\n b {\n\n println()\n }\n}"),
            None
        );
    }

    #[test]
    fn error_checks_and_multiline_signatures() {
        assert_eq!(
            first("package p\nfunc f(){\n _, err := read()\n\n if err != nil { return }\n}"),
            Some(4)
        );
        assert_eq!(
            first("package p\nfunc f(){\n _, err := read()\n\n if err != nil {} else {}\n}"),
            None
        );
        assert_eq!(
            first("package p\nfunc f(x int,\n y bool) error { return nil }"),
            Some(3)
        );
        assert_eq!(
            first("package p\nfunc f(i any){\n switch v := (i).(type) {}\n}"),
            Some(3)
        );
    }

    #[test]
    fn single_statement_edges_and_nested_literals() {
        assert_eq!(
            first("package p\nfunc f(){\n if ok {\n  call()\n\n }\n}"),
            Some(5)
        );
        assert_eq!(
            first("package p\nfunc f(){\n if ok {\n  a()\n  b()\n\n }\n}"),
            None
        );
        assert_eq!(
            first("package p\nvar rows = [][]int{\n {1,\n 2},\n}"),
            Some(3)
        );
        assert_eq!(
            first("package p\nvar x = []interface{}{\n T{\n  A: 1,\n }}"),
            Some(5)
        );
        assert_eq!(
            first(
                "package p\nfunc f(){\n err := run(func(){\n  call()\n })\n\n if err != nil {return}\n}"
            ),
            Some(6)
        );
    }

    #[test]
    fn grouped_closures_and_multiline_strings_remain_unchanged() {
        assert_eq!(
            first("package p\nvar (\n a = func(){\n  b()\n }\n b = func(){\n  c()\n }\n)"),
            None
        );
        assert_eq!(
            first("package p\nfunc f() string {\n return `foo\nbar\n`\n}"),
            None
        );
        assert_eq!(first("package p\n//count+1\n"), None);
        assert_eq!(
            first("package p\n//go:embed x\nvar x string\nvar y string\n"),
            None
        );
    }

    #[test]
    fn nested_parens_keep_pointer_conversions_and_calls() {
        assert_eq!(first("package p\nvar x = []byte((``))"), Some(2));
        assert_eq!(first("package p\nvar t = typ((pkg.T)(nil))"), Some(2));
        assert_eq!(first("package p\nvar t = typ((*pkg.T)(nil))"), None);
        assert_eq!(first("package p\nvar t = typ(pkg.T(nil))"), None);
    }

    #[test]
    fn function_results_and_empty_closures() {
        assert_eq!(
            first("package p\nfunc f(x int,\n y int) func(T) U { return nil }"),
            Some(3)
        );
        assert_eq!(
            first("package p\nvar _ = call(func(x int,\n y int) {\n})"),
            None
        );
    }

    #[test]
    fn literals_in_a_mixed_layout() {
        assert_eq!(first("package p\nvar ps = []*P{{1},\n {2}}"), Some(2));
        assert_eq!(
            first("package p\nvar ps = []struct{X int}{\n {1}, {2},\n {3},\n}"),
            Some(3)
        );
        assert_eq!(first("package p\nvar ps = []P{\n {1}, {2},\n}"), None);
    }

    #[test]
    fn split_short_assignments_but_not_binary_or_multiple_values() {
        assert_eq!(
            first("package p\nfunc f(){\n x :=\n  call(a,b)\n}"),
            Some(3)
        );
        assert_eq!(
            first("package p\nfunc f(){\n x :=\n  a + b\n a,b :=\n  x,y\n}"),
            None
        );
        assert_eq!(first("package p\nvar x = 1e-02\n"), None);
        assert_eq!(first("package p\n/* Values */\nvar (\n x int\n)\n"), None);
        let src = File::parse("package p\nfunc f(A[T], B[T]) {}").unwrap();
        assert_eq!(first_change(&src, &json!({"extra-rules":true})), None);
    }

    #[test]
    fn extra_parameter_grouping_is_opt_in() {
        let src = File::parse("package p\nfunc f(a int,b int) {}").unwrap();
        assert_eq!(first_change(&src, &Value::Null), None);
        for v in [
            json!({"extra-rules":true}),
            json!({"extra":{"group-params":true}}),
        ] {
            assert_eq!(first_change(&src, &v), Some(2));
            let src = File::parse("package p\nfunc f(a int,\n b int,\n) {}").unwrap();
            assert_eq!(first_change(&src, &v), None);
        }
    }
}
