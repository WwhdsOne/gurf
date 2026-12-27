//! G305 follows direct selectors and their defining short declarations.
use super::{config::Source, flow::package};
use crate::errcheck::{
    symbols::Project,
    syntax::{Expr, Scope, Source as GoSource, Step, end_of, ident, spans, specs},
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

const MESSAGE: &str = "File traversal when extracting zip/tar archive";

// gosec v2.29.0 checks the receiver type, not the selected field's name.
fn selector(
    src: &GoSource<'_>,
    project: &mut Project<'_>,
    scopes: &[Scope],
    start: usize,
    end: usize,
) -> bool {
    let f = src.f;
    end >= start + 3
        && f.text(end - 2) == "."
        && ident(f.text(end - 1))
        && matches!(
            project
                .resolve(&src.expr(start, end - 2, scopes))
                .ty
                .as_str(),
            "*archive/zip.File" | "*archive/tar.Header"
        )
}

pub(super) fn check(s: &Source<'_>, mut emit: impl FnMut(usize, &'static str, &'static str)) {
    let f = s.f;
    let paths = [
        f.import("path", "path"),
        f.import("path/filepath", "filepath"),
    ];
    if paths.iter().all(Option::is_none)
        || f.import("archive/zip", "zip").is_none() && f.import("archive/tar", "tar").is_none()
    {
        return;
    }
    let src = GoSource::new(f, f.text(1));
    let mut project = Project::new(Path::new(""), src.pkg);
    project.local.index(&src);
    let mut scopes = vec![Scope::new()];
    let mut bodies = HashMap::new();
    let mut names = HashSet::new();
    for i in 1..f.tokens.len() {
        match f.text(i) {
            "func" => {
                let Some(sig) = src.function(i) else {
                    continue;
                };
                if f.text(sig.body) == "{" {
                    let mut params = Scope::new();
                    for open in sig.receiver.into_iter().chain([sig.params]) {
                        for (name, ty) in src.fields(open) {
                            if !name.is_empty() {
                                params.insert(name.to_owned(), Expr::ty(ty));
                            }
                        }
                    }
                    bodies.insert(sig.body, params);
                }
            }
            "{" => scopes.push(bodies.remove(&i).unwrap_or_default()),
            "}" => {
                scopes.pop();
            }
            "var" => {
                for at in specs(f, i + 1) {
                    let value = if f.text(at + 1) == "=" {
                        src.expr(at + 2, end_of(f, at + 2), &scopes)
                    } else {
                        Expr::ty(src.value_type(at + 1))
                    };
                    scopes.last_mut().unwrap().insert(f.text(at).into(), value);
                }
            }
            ":=" => {
                let mut first = i - 1;
                while first >= 2 && f.text(first - 1) == "," && ident(f.text(first - 2)) {
                    first -= 2;
                }
                let range = f.text(i + 1) == "range";
                let mut start = i + 1 + usize::from(range);
                let mut end = end_of(f, start);
                if range {
                    end = crate::ineffassign::control_body(f, start, end).unwrap_or(end);
                }
                let split = !range && f.text(end) == ",";
                let mut locals = Scope::new();
                for (slot, at) in (first..i).step_by(2).enumerate() {
                    if split && slot > 0 {
                        start = end + 1;
                        end = end_of(f, start);
                    }
                    if f.text(at) == "_" {
                        continue;
                    }
                    let mut value = src.expr(start, end, &scopes);
                    if range {
                        if slot == 1 {
                            value.steps.push(Step::Index)
                        } else {
                            value = Expr::default();
                        }
                    } else {
                        if (split || slot == 0) && selector(&src, &mut project, &scopes, start, end)
                        {
                            // binding() returns the final identifier of a grouped declaration.
                            names.insert((f.text(at), i - 1));
                        }
                        if !split {
                            value = value.slot(slot);
                        }
                    }
                    locals.insert(f.text(at).to_owned(), value);
                }
                if range && f.text(end) == "{" {
                    bodies.insert(end, locals);
                } else {
                    scopes.last_mut().unwrap().extend(locals);
                }
            }
            name if paths.contains(&Some(name))
                && f.text(i + 2) == "Join"
                && f.text(i + 3) == "("
                && package(f, i, name)
                && spans(f, i + 3, false).into_iter().any(|(a, b)| {
                    selector(&src, &mut project, &scopes, a, b)
                        || a + 1 == b
                            && s.declaration(a)
                                .is_some_and(|decl| names.contains(&(f.text(a), decl)))
                }) =>
            {
                emit(i, "G305", MESSAGE);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(src: &str) -> Vec<usize> {
        let f = crate::File::parse(src).unwrap();
        let mut rows = vec![];
        check(&Source::new(&f), |at, code, msg| {
            assert_eq!(code, "G305");
            assert_eq!(msg, MESSAGE);
            rows.push(f.tokens[at].line)
        });
        rows
    }

    #[test]
    fn direct_receivers_and_short_declarations_preserve_identity() {
        let src = r#"package p
import ( z "archive/zip"; t "archive/tar"; fp "path/filepath" )
type Item struct {Name string}
func f(a *z.File, h *t.Header, item Item, value z.File) {
 _ = fp.Join(a.Name, h.Name)
 _ = fp.Join("links", h.Linkname)
 local, title := item.Name, a.Name
 _ = fp.Join(local)
 _ = fp.Join(title)
 { title := item.Name; _ = fp.Join(title) }
 _ = fp.Join(title)
 _ = fp.Join(value.Name, a.FileHeader.Name)
 var copy = h.Name
 _ = fp.Join(copy)
 _ = fp.Join(fp.Base(a.Name))
}"#;
        assert_eq!(lines(src), [5, 6, 9, 11]);
    }

    #[test]
    fn reader_elements_and_shadowed_package_names() {
        let src = r#"package p
import ("archive/zip";"archive/tar";"path")
func f(r *zip.Reader, tr *tar.Reader) {
 for _, e := range r.File {
   _ = path.Join(e.Name)
 }
 _ = path.Join(r.File[0].Name)
 h, _ := tr.Next()
 _ = path.Join(h.Name)
 { path := struct{ Join func(string)string }{}; _ = path.Join(h.Name) }
}"#;
        assert_eq!(lines(src), [5, 7, 9]);
    }
}
