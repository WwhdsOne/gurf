//! G113 checks constant Header.Set keys on the same HTTP writer or header parameter.
use super::{config::Source, flow::package};
use crate::{
    errcheck::syntax::{end_of, ident},
    gocritic::arguments,
};
use std::collections::HashMap;

const MESSAGE: &str = "Setting both Transfer-Encoding and Content-Length headers may enable request smuggling attacks";

// Stop at assignments rather than assuming a variable still denotes its
// initializer.
fn reassigned(s: &Source<'_>, decl: usize, at: usize) -> bool {
    let f = s.f;
    (decl + 1..at).any(|i| f.text(i) == f.text(at) && f.text(i + 1) == "=" && f.text(i - 1) != ".")
}

// Follow local aliases backwards to a typed parameter. A fresh Header
// created with make or a literal has no such origin in the upstream rule.
fn origin<'a>(s: &Source<'a>, mut end: usize, http: &str, test: &str) -> Option<(usize, &'a str)> {
    let f = s.f;
    let mut writer = false;
    loop {
        if end >= 5
            && f.text(end - 1) == ")"
            && f.text(end - 2) == "("
            && f.text(end - 3) == "Header"
            && f.text(end - 4) == "."
        {
            if writer {
                return None;
            }
            writer = true;
            end -= 4;
        }
        let at = end.checked_sub(1)?;
        if !ident(f.text(at)) || at == 0 || matches!(f.text(at - 1), "." | "go" | "defer") {
            return None;
        }
        let decl = s.declaration(at)?;
        if decl == 0 || decl >= at || reassigned(s, decl, at) {
            return None;
        }
        // Grouped parameters share a type token but have different names.
        let id = (decl, f.text(at));
        if matches!(f.text(decl - 1), "(" | ",") {
            let std = package(f, decl + 1, http)
                && f.text(decl + 3) == if writer { "ResponseWriter" } else { "Header" };
            let recorder = writer
                && f.text(decl + 1) == "*"
                && package(f, decl + 2, test)
                && f.text(decl + 4) == "ResponseRecorder";
            return (std || recorder).then_some(id);
        }
        if !matches!(f.text(decl + 1), ":=" | "=") {
            return None;
        }
        let start = decl + 2;
        end = end_of(f, start);
        if end > at || !matches!(end.checked_sub(start)?, 1 | 5) {
            return None;
        }
        if writer
            && package(f, start, test)
            && f.text(start + 2) == "NewRecorder"
            && f.text(start + 3) == "("
        {
            return Some(id);
        }
    }
}

pub(super) fn check(s: &Source<'_>, mut emit: impl FnMut(usize, &'static str, &'static str)) {
    let f = s.f;
    let http = f.import("net/http", "http").unwrap_or_default();
    let test = f
        .import("net/http/httptest", "httptest")
        .unwrap_or_default();
    if http.is_empty() && test.is_empty() {
        return;
    }
    let mut operations = HashMap::new();
    for i in 2..f.tokens.len() {
        if f.text(i) != "Set" || f.text(i - 1) != "." || f.text(i + 1) != "(" {
            continue;
        }
        let args = arguments(f, i + 1);
        let &[(start, last), _] = args.as_slice() else {
            continue;
        };
        if (start..=last).any(|at| {
            ident(f.text(at))
                && (s.global_var(at)
                    || s.declaration(at)
                        .is_some_and(|decl| reassigned(s, decl, at)))
        }) {
            continue;
        }
        let Some(key) = s.string(start, last + 1) else {
            continue;
        };
        let slot = if key.eq_ignore_ascii_case("transfer-encoding") {
            0
        } else if key.eq_ignore_ascii_case("content-length") {
            1
        } else {
            continue;
        };
        if let Some(id) = origin(s, i - 1, http, test) {
            operations.entry(id).or_insert([None; 2])[slot] = Some(i + 1);
        }
    }
    // Report once per origin, at the later of the last writes to the two keys.
    let mut positions = operations
        .into_values()
        .filter_map(|[a, b]| Some(a?.max(b?)))
        .collect::<Vec<_>>();
    positions.sort_unstable();
    for pos in positions {
        emit(pos, "G113", MESSAGE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(body: &str) -> Vec<usize> {
        let src = format!("package p\nimport h \"net/http\"\n{body}");
        let f = crate::File::parse(&src).unwrap();
        let mut positions = Vec::new();
        check(&Source::new(&f), |i, code, text| {
            assert_eq!(code, "G113");
            assert_eq!(text, MESSAGE);
            assert_eq!(f.text(i), "(");
            positions.push(f.tokens[i].line);
        });
        positions
    }

    #[test]
    fn groups_aliases_and_reports_last_relevant_set() {
        assert_eq!(
            rows(
                r#"const length = "CONTENT-" + "length"
func f(w h.ResponseWriter, x string) {
    a := w.Header()
    b := a
    w.Header().Set(length, x)
    a.Set("Transfer-Encoding", x)
    b.Set(length, x)
    a.Set("X-Test", x)
}"#
            ),
            [9]
        );
    }

    #[test]
    fn recognizes_local_recorder_and_import_alias() {
        assert_eq!(
            rows(
                r#"import mock "net/http/httptest"
func f(x string) {
    w := mock.NewRecorder()
    a := w.Header()
    a.Set("Content-Length", x)
    w.Header().Set("Transfer-Encoding", x)
}"#
            ),
            [8]
        );
    }

    #[test]
    fn writer_identity_is_not_the_grouped_type_or_spelling() {
        assert!(
            rows(
                r#"func f(a, b h.ResponseWriter, x string) {
    a.Header().Set("Transfer-Encoding", x)
    b.Header().Set("Content-Length", x)
}
func g(a h.ResponseWriter, x string) { a.Header().Set("Content-Length", x) }"#
            )
            .is_empty()
        );
    }

    #[test]
    fn mutation_and_global_variables_do_not_count_as_constants() {
        assert!(
            rows(
                r#"var key = "Transfer-Encoding"
func f(a, b h.Header, name, value string) {
    a.Set("Content-Length", value)
    a.Set(key, value)
    k := "Transfer-Encoding"
    k = name
    a.Set(k, value)
    a = b
    a.Set("Transfer-Encoding", value)
}"#
            )
            .is_empty()
        );
    }

    #[test]
    fn only_set_on_known_http_values_and_constant_names() {
        assert!(
            rows(
                r#"type Custom interface { Set(string, string) }
func f(c Custom, m h.Header, x string) {
    c.Set("Transfer-Encoding", x)
    c.Set("Content-Length", x)
    m.Set("Transfer-Encoding", x)
    m.Add("Content-Length", x)
    m.Set(x, x)
    defer m.Set("Content-Length", x)
    n := make(h.Header)
    n.Set("Content-Length", x)
    n.Set("Transfer-Encoding", x)
}"#
            )
            .is_empty()
        );
    }
}
