use super::{ident, raw, seq};
use crate::{File, Finding};

pub(super) fn check(f: &File<'_>, out: &mut Vec<Finding>, test: bool) {
    let mut blocks = Vec::new();
    for (i, t) in f.tokens.iter().enumerate() {
        match t.text {
            "{" => blocks.push(i),
            "}" => {
                blocks.pop();
            }
            "func" => {
                if let Some(pos) = redundant_return(f, i) {
                    out.push(f.finding(pos, "S1023", "redundant return statement"));
                }
            }
            "switch" => switch_breaks(f, i, out),
            "if" => {
                if let Some(message) = bool_return(f, i) {
                    out.push(f.finding(i, "S1008", message));
                }
            }
            "var" if !blocks.is_empty() && merge(f, i, *blocks.last().unwrap()) => {
                out.push(f.finding(
                    i,
                    "S1021",
                    "should merge variable declaration with assignment on next line",
                ));
            }
            "for" => {
                if let Some(replacement) = append(f, i) {
                    out.push(f.finding(
                        i,
                        "S1011",
                        format!("should replace loop with {replacement}"),
                    ));
                }
            }
            "==" | "!=" if !test && i > 0 => {
                if let Some((start, replacement)) = bool_comparison(f, i) {
                    out.push(f.finding(start,"S1002",format!("should omit comparison to bool constant, can be simplified to {replacement}")));
                }
            }
            _ => {}
        }
    }
}

fn skip(f: &File<'_>, i: usize) -> usize {
    f.pair(i).filter(|&j| j > i).unwrap_or(i) + 1
}
fn after(f: &File<'_>, i: usize) -> usize {
    i + usize::from(f.text(i) == ";")
}
fn before(f: &File<'_>, i: usize) -> usize {
    i.saturating_sub(1 + usize::from(i > 0 && f.text(i - 1) == ";"))
}

fn redundant_return(f: &File<'_>, i: usize) -> Option<usize> {
    let mut j = i + 1;
    if f.text(j) == "(" && ident(f.text(skip(f, j))) && f.text(skip(f, j) + 1) == "(" {
        j = skip(f, j);
    }
    if ident(f.text(j)) {
        j += 1;
    }
    if f.text(j) == "[" {
        j = skip(f, j);
    }
    if f.text(j) != "(" {
        return None;
    }
    let body = skip(f, j);
    if f.text(body) != "{" {
        return None;
    }
    let ret = before(f, f.pair(body)?);
    (f.text(ret) == "return" && f.text(ret - 1) != ":").then_some(ret)
}

fn switch_breaks(f: &File<'_>, i: usize, out: &mut Vec<Finding>) {
    let mut j = i + 1;
    while !matches!(f.text(j), "" | "{" | "}") {
        j = skip(f, j);
    }
    let Some(end) = f.pair(j).filter(|&end| end > j) else {
        return;
    };
    let mut body = None;
    j += 1;
    while j <= end {
        if j == end || matches!(f.text(j), "case" | "default") {
            let last = before(f, j);
            if body.is_some_and(|first| last > first)
                && f.text(last) == "break"
                && f.text(last - 1) != ":"
            {
                out.push(f.finding(last, "S1023", "redundant break statement"));
            }
            body = None;
        } else if body.is_none() && f.text(j) == ":" {
            body = Some(j + 1);
        }
        j = skip(f, j);
    }
}

fn bool_return(f: &File<'_>, i: usize) -> Option<String> {
    if i == 0 || f.text(i - 1) == "else" {
        return None;
    }
    // Only the final two statements qualify, not the tail of a series of ifs.
    let prev = before(f, i);
    if f.text(prev) == "}"
        && let Some(open) = f.pair(prev)
    {
        let mut j = open;
        while j > 0 && !matches!(f.text(j - 1), "{" | "}" | ";") {
            j -= 1;
            if f.text(j) == "if" {
                return None;
            }
        }
    }
    let mut op = None;
    let mut body = i + 1;
    while f.text(body) != "{" {
        match f.text(body) {
            "" | ";" | "}" | "&&" | "||" => return None,
            "==" | "!=" | "<" | ">" | "<=" | ">=" => op = Some(body),
            _ => {}
        }
        body = skip(f, body);
    }
    let close = f.pair(body)?;
    let tail = after(f, close + 1);
    let (a, b) = (f.text(body + 2), f.text(tail + 1));
    if body == i + 1
        || f.text(body + 1) != "return"
        || after(f, body + 3) != close
        || f.text(tail) != "return"
        || !matches!((a, b), ("true", "false") | ("false", "true"))
        || f.text(after(f, tail + 2)) != "}"
    {
        return None;
    }
    let region =
        &f.src[f.tokens[i - 1].start + f.text(i - 1).len()..f.tokens[after(f, tail + 2)].start];
    if region.contains("//") || region.contains("/*") {
        return None;
    }
    let orig;
    let negated;
    if let Some(k) = op {
        let left = raw(f, i + 1, k);
        let right = raw(f, k + 1, body);
        let inv = match f.text(k) {
            "==" => "!=",
            "!=" => "==",
            "<" => ">=",
            "<=" => ">",
            ">=" => "<",
            ">" if matches!(f.text(i + 1), "len" | "cap" | "copy") && right == "0" => "==",
            _ => "<=",
        };
        orig = format!("{left} {} {right}", f.text(k));
        negated = format!("{left} {inv} {right}");
    } else {
        orig = raw(f, i + 1, body).to_owned();
        negated = if f.text(i + 1) == "!" {
            raw(f, i + 2, body).to_owned()
        } else if body == i + 2 || matches!(f.text(body - 1), ")" | "]") {
            format!("!{orig}")
        } else {
            format!("!({orig})")
        };
    }
    let result = if a == "true" { &orig } else { &negated };
    Some(format!(
        "should use 'return {result}' instead of 'if {orig} {{ return {a} }}; return {b}'"
    ))
}

fn end_stmt(f: &File<'_>, mut i: usize, limit: usize) -> usize {
    while i < limit && f.text(i) != ";" {
        i = skip(f, i);
        if i < limit
            && f.tokens[i].line > f.tokens[i - 1].line
            && !matches!(
                f.text(i - 1),
                "," | "."
                    | "="
                    | "+"
                    | "-"
                    | "*"
                    | "&"
                    | "|"
                    | "||"
                    | "&&"
                    | "func"
                    | "struct"
                    | "interface"
            )
        {
            break;
        }
    }
    i
}

fn merge(f: &File<'_>, i: usize, block: usize) -> bool {
    let name = f.text(i + 1);
    if !ident(name) || name == "_" || matches!(f.text(i + 2), "," | "=") {
        return false;
    }
    let end = f.pair(block).unwrap();
    let next = after(f, end_stmt(f, i, end));
    if !seq(f, next, &[name, "="]) || (i + 2..next).any(|j| f.text(j) == "=") {
        return false;
    }
    let finish = end_stmt(f, next + 2, end);
    if (next + 2..finish).any(|j| f.text(j) == name && f.text(j - 1) != ".") {
        return false;
    }
    !(finish..end).any(|j| {
        if f.text(j) != name || f.text(j - 1) == "." {
            return false;
        }
        let mut op = j + 1;
        while f.text(op) == "," && ident(f.text(op + 1)) {
            op += 2;
        }
        matches!(
            f.text(op),
            "=" | ":="
                | "+="
                | "-="
                | "*="
                | "/="
                | "%="
                | "^="
                | "|="
                | "&="
                | "<<="
                | ">>="
                | "&^="
        )
    })
}

fn slice<'a>(f: &File<'a>, at: usize, name: &str) -> Option<&'a str> {
    for j in (1..at).rev() {
        if f.text(j) == "func" {
            break;
        }
        if f.text(j) != name || f.text(j - 1) == "." {
            continue;
        }
        let mut k = j + 1;
        if f.text(k) == ":=" {
            k += 1;
        }
        if seq(f, k, &["make", "("]) {
            k += 2;
        }
        if seq(f, k, &["[", "]"]) && ident(f.text(k + 2)) {
            return Some(raw(
                f,
                k,
                k + 3 + 2 * usize::from(f.text(k + 3) == "." && ident(f.text(k + 4))),
            ));
        }
        if matches!(f.text(k), "[" | "map" | "string" | "range") || f.text(k).starts_with('"') {
            return Some("");
        }
    }
    None
}

fn append(f: &File<'_>, i: usize) -> Option<String> {
    let values = seq(f, i + 1, &["_", ","]);
    let var = i + if values { 3 } else { 1 };
    let item = f.text(var);
    let src = f.text(var + 3);
    let mut first = var + 5;
    if !ident(item)
        || !ident(src)
        || !matches!(f.text(var + 1), ":=" | "=")
        || f.text(var + 2) != "range"
        || f.text(var + 4) != "{"
    {
        return None;
    }
    let end = f.pair(var + 4)?;
    let mut value = item;
    let indexed = !values && f.text(first + 1) != ":=";
    if !values && !indexed {
        if !seq(f, first + 1, &[":=", src, "[", item, "]"]) {
            return None;
        }
        value = f.text(first);
        first = after(f, first + 6);
    }
    let dst = f.text(first);
    if !ident(dst)
        || dst == value
        || dst == item
        || !seq(f, first + 1, &["=", "append", "(", dst, ","])
    {
        return None;
    }
    let arg = first + 6;
    let close = f.pair(first + 3)?;
    if after(f, close + 1) != end {
        return None;
    }
    if indexed {
        if !seq(f, arg, &[src, "[", item, "]"]) || close != arg + 4 {
            return None;
        }
    } else if f.text(arg) != value || close != arg + 1 {
        return None;
    }
    let target = slice(f, i, dst)?;
    if target.is_empty() || slice(f, i, src).is_some_and(|t| t != target) {
        return None;
    }
    Some(format!("{dst} = append({dst}, {src}...)"))
}

fn bool_comparison(f: &File<'_>, i: usize) -> Option<(usize, String)> {
    let left = matches!(f.text(i - 1), "true" | "false");
    let (start, end, constant) = if left {
        let mut end = i + 1;
        while f.text(end) == "!" {
            end += 1;
        }
        if !ident(f.text(end)) {
            return None;
        }
        end += 1;
        while f.text(end) == "." && ident(f.text(end + 1)) {
            end += 2;
        }
        (i + 1, end, f.text(i - 1))
    } else {
        if !matches!(f.text(i + 1), "true" | "false") || !ident(f.text(i - 1)) {
            return None;
        }
        let mut start = i - 1;
        while start >= 2 && f.text(start - 1) == "." && ident(f.text(start - 2)) {
            start -= 2;
        }
        while start > 0 && f.text(start - 1) == "!" {
            start -= 1;
        }
        (start, i, f.text(i + 1))
    };
    let name = f.text(end - 1);
    if matches!(name, "true" | "false")
        || (0..start)
            .rev()
            .any(|j| f.text(j) == name && matches!(f.text(j + 1), "any" | "interface"))
    {
        return None;
    }
    let original = raw(f, start, end);
    let bare = original.trim_start_matches('!');
    let negate = (f.text(i) == "==") != (constant == "true");
    let odd = !(original.len() - bare.len()).is_multiple_of(2);
    Some((
        if left { i - 1 } else { start },
        if odd != negate {
            format!("!{bare}")
        } else {
            bare.to_owned()
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(src: &str, test: bool) -> Vec<Finding> {
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &mut out, test);
        out.sort_by_key(|f| (f.line, f.column));
        out
    }

    #[test]
    fn only_trailing_branches_without_labels_or_results() {
        let src = r#"package p
func f(v int) {
    switch v {
    case 1: break
    case 2: f(v); break
    default: if v==0 {break}
    }
    return
}
func g()(v int){return}
func h(){select{case <-ch: f(0); break}}"#;
        let out = scan(src, false);
        assert_eq!(
            out.iter().map(|d| (d.code, d.line)).collect::<Vec<_>>(),
            [("S1023", 5), ("S1023", 8)]
        );
    }

    #[test]
    fn simplify_boolean_return_but_leave_comments_and_series_alone() {
        let src = r#"package p
func f(x bool)bool{if !x{return false};return true}
func g(x int)bool{if x==1{return false};return true}
func h(x int)bool{if x==1{return false}; if x==2{return true};return false}
func i(x bool)bool{if x{/*reason*/return false};return true}
func j(x bool)bool{if x && ready(){return false};return true}"#;
        let out = scan(src, true);
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[0].message,
            "should use 'return x' instead of 'if !x { return false }; return true'"
        );
        assert_eq!(
            out[1].message,
            "should use 'return x != 1' instead of 'if x == 1 { return false }; return true'"
        );
    }

    #[test]
    fn avoid_self_references_reassignments_and_non_slice_ranges() {
        let src = r#"package p
func f(values []int,m map[int]int, data []string) {
    var x int
    x = 3
    var y int
    y = y + 3
    var z int
    z = 0
    z += 2
    var dst []int
    for _, v := range values { dst = append(dst,v) }
    for i := range values { dst = append(dst,values[i]) }
    for _, v := range m { dst = append(dst,v) }
    for _, v := range data { dst = append(dst,v) }
    for _, row := range index { for _, v := range row { dst = append(dst,v) } }
    return x, y
}"#;
        let out = scan(src, false);
        assert_eq!(
            out.iter().map(|d| (d.code, d.line)).collect::<Vec<_>>(),
            [("S1021", 3), ("S1011", 11), ("S1011", 12)]
        );
    }

    #[test]
    fn omit_bool_comparisons_in_production_only() {
        let src = "package p; func f(x bool)bool{return !x == false}";
        assert!(scan(src, true).is_empty());
        assert_eq!(
            scan(src, false)[0].message,
            "should omit comparison to bool constant, can be simplified to x"
        );
        assert!(scan("package p; func f(x any)bool{return x == false}", false).is_empty());
    }
}
