use crate::File;

pub(super) fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c == '_' || c.is_alphabetic())
}

// Work on half-open token ranges. Nested expressions have already been
// paired by File::parse, including composite literals and function bodies.
pub(super) fn find(f: &File<'_>, mut i: usize, end: usize, items: &[&str]) -> usize {
    while i < end && !items.contains(&f.text(i)) {
        i = f.pair(i).filter(|&k| k > i).unwrap_or(i) + 1;
    }
    i
}

fn newline(f: &File<'_>, i: usize) -> bool {
    let s = f.text(i);
    if !f
        .tokens
        .get(i + 1)
        .is_some_and(|t| t.line > f.tokens[i].line)
    {
        return false;
    }
    matches!(
        s,
        ")" | "}" | "]" | "++" | "--" | "break" | "continue" | "return" | "fallthrough"
    ) || (!matches!(
        s,
        "if" | "else"
            | "for"
            | "func"
            | "var"
            | "const"
            | "type"
            | "struct"
            | "interface"
            | "go"
            | "switch"
            | "select"
            | "case"
            | "map"
            | "chan"
            | "range"
            | "defer"
            | "goto"
    ) && s.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '"' | '\'' | '`')))
}

pub(super) fn statement_end(f: &File<'_>, mut i: usize, limit: usize) -> usize {
    while i < limit && f.text(i) != ";" {
        let last = f.pair(i).filter(|&k| k > i).unwrap_or(i);
        i = last + 1;
        if newline(f, last) {
            break;
        }
    }
    i.min(limit)
}

pub(super) struct Signature {
    pub receiver: Option<usize>,
    pub params: usize,
    pub results: Option<usize>,
    pub body: usize,
}

pub(super) fn signature(f: &File<'_>, i: usize) -> Option<Signature> {
    let mut p = i + 1;
    let mut receiver = None;
    if f.text(p) == "(" {
        let next = f.pair(p)? + 1;
        if ident(f.text(next))
            && !matches!(f.text(next), "func" | "struct" | "interface")
            && f.text(next + 1) == "("
        {
            receiver = Some(p);
            p = next;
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
    while j < f.tokens.len() && !newline(f, j - 1) {
        match f.text(j) {
            "{" => {
                return Some(Signature {
                    receiver,
                    params: p,
                    results,
                    body: j,
                });
            }
            "(" | "[" => j = f.pair(j)? + 1,
            "struct" | "interface" if f.text(j + 1) == "{" => j = f.pair(j + 1)? + 1,
            "*" | "." | "<-" => j += 1,
            name if ident(name) => j += 1,
            _ => break,
        }
    }
    None
}

pub(crate) fn parameters(f: &File<'_>, open: usize) -> Vec<usize> {
    let end = f.pair(open).unwrap();
    let mut i = open + 1;
    let mut names = vec![];
    let mut named = false;
    while i < end {
        let next = find(f, i, end, &[","]);
        if !ident(f.text(i))
            || matches!(f.text(i), "func" | "chan" | "struct" | "interface" | "map")
            || f.text(i + 1) == "."
        {
            return vec![];
        }
        named |= i + 1 < next;
        names.push(i);
        i = next + 1;
    }
    if !named {
        names.clear();
    }
    names
}

pub(crate) fn control_body(f: &File<'_>, mut i: usize, end: usize) -> Option<usize> {
    let mut literal = false;
    while i < end {
        match f.text(i) {
            "func" => {
                i = f.pair(signature(f, i)?.body)?;
                literal = false;
            }
            "struct" | "interface" if f.text(i + 1) == "{" => {
                i = f.pair(i + 1)?;
                literal = true;
            }
            "[" => {
                let close = f.pair(i)?;
                literal |= close == i + 1
                    || f.text(i + 1) == "..."
                    || matches!(
                        f.text(i - 1),
                        "map" | "range" | ":=" | "=" | "==" | "!=" | ","
                    );
                i = close;
            }
            "(" => {
                // A conversion such as []byte(s) ends the type just as a
                // literal such as []byte{'a'} does.
                i = f.pair(i)?;
                literal = false;
            }
            "{" if literal => {
                i = f.pair(i)?;
                literal = false;
            }
            "{" => return Some(i),
            ";" => literal = false,
            _ => {}
        }
        i += 1;
    }
    None
}
