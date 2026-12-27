//! Encode types with an explicit continuation stack. A callback parameter
//! can itself contain a callback, a result tuple or a generic container.
use super::{File, MAX_TYPE_BYTES, Source, ident, newline, spans};

#[derive(Clone, Copy)]
struct Group {
    first: usize,
    ty: usize,
    count: usize,
}

// Consume fields from the right: in "a, b, c T" one parse of T supplies
// all three names. In "(int, error)" the two types stay independent.
fn groups(f: &File<'_>, open: usize) -> impl Iterator<Item = Group> {
    let mut fields = spans(f, open, false);
    std::iter::from_fn(move || {
        let (i, end) = fields.pop()?;
        let named = ident(f.text(i))
            && i + 1 < end
            && !matches!(f.text(i), "func" | "map" | "chan" | "interface" | "struct")
            && f.text(i + 1) != "."
            && !(f.text(i + 1) == "[" && f.pair(i + 1) == Some(end - 1));
        let mut first = i;
        if named {
            while let Some(&(a, b)) = fields.last()
                && a + 1 == b
                && b + 1 == first
                && ident(f.text(a))
            {
                first = a;
                fields.pop();
            }
        }
        Some(Group {
            first,
            ty: i + usize::from(named),
            count: (i - first) / 2 + 1,
        })
    })
}

enum Task {
    Type(usize),
    ArgumentEnd(usize),
    MapValue(usize),
    Fields(usize),
    Field(Group, bool),
    Repeat(usize, usize),
    Results(usize),
    Resume(usize),
    Close(&'static str),
}

impl<'a> Source<'a> {
    pub fn fields(&self, open: usize) -> Vec<(&'a str, String)> {
        let mut fields = Vec::new();
        let mut remaining = MAX_TYPE_BYTES;
        for group in groups(self.f, open) {
            let ty = self.ty(group.ty).0;
            if group.count > remaining / (ty.len() + 1) {
                return vec![("", String::new())];
            }
            remaining -= group.count * (ty.len() + 1);
            for n in (1..group.count).rev() {
                fields.push((self.f.text(group.first + 2 * n), ty.clone()));
            }
            let name = if group.first == group.ty {
                ""
            } else {
                self.f.text(group.first)
            };
            fields.push((name, ty));
        }
        fields.reverse();
        fields
    }

    pub fn ty(&self, start: usize) -> (String, usize) {
        let f = self.f;
        let mut out = String::new();
        let mut cursor = start;
        // The common single-atom type needs no stack allocation.
        let mut first = Some(Task::Type(start));
        let mut tasks = Vec::new();
        while let Some(task) = first.take().or_else(|| tasks.pop()) {
            match task {
                Task::Type(at) => {
                    let (atom, next) = self.type_atom(at);
                    cursor = next;
                    if out.len() + atom.len() > MAX_TYPE_BYTES {
                        return (String::new(), cursor);
                    }
                    let function = next > at && f.text(next) == "(" && f.text(next - 1) == "func";
                    let arguments = !atom.is_empty() && f.text(next) == "[";
                    if !function && !arguments && out.is_empty() && tasks.is_empty() {
                        return (atom, next);
                    }
                    out.push_str(&atom);
                    if function {
                        tasks.push(Task::Close("]]"));
                        tasks.push(Task::Results(f.pair(next).unwrap() + 1));
                        tasks.push(Task::Fields(next));
                    } else if arguments {
                        let close = f.pair(next).unwrap();
                        out.push('[');
                        if f.text(next - 1) == "map" {
                            tasks.push(Task::MapValue(close));
                        } else {
                            tasks.push(Task::ArgumentEnd(close));
                        }
                        tasks.push(Task::Type(next + 1));
                    }
                }
                Task::ArgumentEnd(close) => {
                    if cursor == close || cursor + 1 == close && f.text(cursor) == "," {
                        out.push(']');
                        cursor = close + 1;
                    } else if cursor < close && f.text(cursor) == "," {
                        out.push(',');
                        tasks.push(Task::ArgumentEnd(close));
                        tasks.push(Task::Type(cursor + 1));
                    } else {
                        return (String::new(), cursor);
                    }
                }
                Task::MapValue(close) => {
                    if cursor != close {
                        return (String::new(), cursor);
                    }
                    out.push(',');
                    tasks.push(Task::Close("]"));
                    tasks.push(Task::Type(close + 1));
                }
                Task::Fields(open) => {
                    tasks.push(Task::Resume(f.pair(open).unwrap() + 1));
                    for field in groups(f, open) {
                        if tasks.len() >= MAX_TYPE_BYTES {
                            return (String::new(), cursor);
                        }
                        tasks.push(Task::Field(field, field.first != open + 1));
                    }
                }
                Task::Field(group, comma) => {
                    if comma {
                        out.push(',');
                    }
                    if group.count > 1 {
                        tasks.push(Task::Repeat(out.len(), group.count - 1));
                    }
                    tasks.push(Task::Type(group.ty));
                }
                Task::Repeat(from, count) => {
                    // Never allocate the expanded form before checking its size.
                    let width = out.len() - from + 1;
                    if count > (MAX_TYPE_BYTES - out.len()) / width {
                        return (String::new(), cursor);
                    }
                    let ty = out[from..].to_owned();
                    for _ in 0..count {
                        out.push(',');
                        out.push_str(&ty);
                    }
                }
                Task::Results(at) => {
                    out.push_str("],out[");
                    if f.text(at) == "(" {
                        tasks.push(Task::Fields(at));
                    } else if !matches!(f.text(at), "" | "{" | ";" | "}" | ")" | "]" | ",")
                        && !newline(f, at)
                    {
                        tasks.push(Task::Type(at));
                    }
                }
                Task::Resume(next) => cursor = next,
                Task::Close(text) => out.push_str(text),
            }
            if out.len() > MAX_TYPE_BYTES {
                return (String::new(), cursor);
            }
        }
        (out, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_composite_results_leave_the_body_and_parameter_scope_intact() {
        let src = r#"package scope
import "os"
func build(f *os.File) map[string]struct{} { f.Close(); return nil }
func anyResult(f *os.File) interface{} { f.Close(); return nil }
func record(f *os.File) struct{ Value string } { f.Close(); return struct{ Value string }{} }
func pending(f *os.File) chan error { f.Close(); return nil }
func receive(f *os.File) <-chan struct{} { f.Close(); return nil }
func send(f *os.File) chan<- interface{} { f.Close(); return nil }
func checked(f *os.File) <-chan map[string]struct{} {
    if err := f.Close(); err != nil {return nil}
    return nil
}
func other() { pending(nil); receive(nil); send(nil); anyResult(nil); build(nil) }"#;
        let file = File::parse(src).unwrap();
        let mut out = Vec::new();
        crate::errcheck::check(&file, &mut out);
        assert_eq!(
            out.iter().map(|item| item.line).collect::<Vec<_>>(),
            [3, 4, 5, 6, 7, 8]
        );
    }

    #[test]
    fn deep_parameter_and_result_lists_preserve_the_leaf_and_end_position() {
        for (prefix, suffix, middle) in [
            ("func(", ")", "fn:[in["),
            ("func() (named ", ")", "fn:[in[],out["),
        ] {
            let src = format!("{}error{};", prefix.repeat(350), suffix.repeat(350));
            let file = File::parse(&src).unwrap();
            let (ty, next) = Source::new(&file, "p").ty(0);
            assert!(ty.starts_with(&middle.repeat(350)));
            assert!(ty.contains("error"));
            assert_eq!(file.text(next), ";");
        }
    }

    #[test]
    fn grouped_fields_share_nested_signatures_but_not_unrelated_types() {
        let src =
            "func(a,b func() (x, y int), c map[int]Box[func(bool)error]) (n,m string, err error)";
        let file = File::parse(src).unwrap();
        let source = Source::new(&file, "p");
        assert_eq!(
            source.ty(0).0,
            "fn:[in[fn:[in[],out[int,int]],fn:[in[],out[int,int]],map[int,p.Box[fn:[in[bool],out[error]]]]],out[string,string,error]]"
        );
        assert_eq!(
            source
                .fields(1)
                .iter()
                .map(|field| field.0)
                .collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
    }

    #[test]
    fn large_shared_signatures_stop_before_group_expansion() {
        let src = format!("{}int{}", "func(a,b,c,d ".repeat(32), ")".repeat(32));
        let file = File::parse(&src).unwrap();
        assert!(Source::new(&file, "p").ty(0).0.is_empty());
    }
}
