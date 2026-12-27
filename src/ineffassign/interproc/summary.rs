use super::{File, Function, Index, Qualified, Ssa, ident, spans};
use crate::ineffassign::syntax::{control_body, find, statement_end};
use std::{collections::HashMap, rc::Rc};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Value {
    Constant(Rc<str>),
    Parameter(usize),
    Computed,
}

pub(super) struct Summary {
    params: usize,
    slots: Vec<Value>,
    work: bool,
}

impl Summary {
    pub(super) fn reportable(&self) -> bool {
        self.work || self.slots.contains(&Value::Computed)
    }
}

fn basic(name: &str) -> bool {
    matches!(
        name,
        "bool"
            | "string"
            | "int"
            | "uint"
            | "byte"
            | "rune"
            | "uintptr"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "float32"
            | "float64"
            | "complex64"
            | "complex128"
    )
}

fn join(a: Value, b: Value) -> Value {
    if a == b { a } else { Value::Computed }
}

struct Frame<'a, 's> {
    f: &'a File<'s>,
    graph: &'a Ssa,
    names: &'a Index<'s>,
    summaries: &'a [Option<Summary>],
    imported: &'a Qualified,
    locals: HashMap<usize, Value>,
    work: bool,
    budget: usize,
}

const WIDTH: usize = 128;

pub(super) fn infer<'s, 'g>(
    f: &File<'s>,
    fun: &Function,
    names: &Index<'s>,
    summaries: &[Option<Summary>],
    imported: &Qualified,
    graph: impl FnOnce() -> &'g Ssa,
) -> Option<Summary> {
    let result = f.pair(fun.params)? + 1;
    let count = if f.text(result) == "(" && f.pair(result)? + 1 == fun.body {
        let slots = spans(f, result, false);
        if !slots.iter().all(|&(a, b)| b == a + 1 && basic(f.text(a))) {
            return None;
        }
        slots.len()
    } else if result + 1 == fun.body && basic(f.text(result)) {
        1
    } else {
        return None;
    };
    let params = spans(f, fun.params, false);
    if count == 0 || count > WIDTH || params.len() > WIDTH {
        return None;
    }
    let mut locals = HashMap::new();
    for (n, &(a, b)) in params.iter().enumerate() {
        if !ident(f.text(a))
            || !(b == a + 1 && n + 1 < params.len() || b == a + 2 && basic(f.text(a + 1)))
        {
            return None;
        }
        locals.insert(a, Value::Parameter(n));
    }
    let mut frame = Frame {
        f,
        graph: graph(),
        names,
        summaries,
        imported,
        locals,
        work: false,
        budget: ((fun.end - fun.body) * 32).clamp(1024, 131072),
    };
    let slots = frame.body(fun.body + 1, fun.end, count)?;
    Some(Summary {
        params: params.len(),
        slots,
        work: frame.work,
    })
}

impl Frame<'_, '_> {
    fn body(&mut self, mut at: usize, end: usize, count: usize) -> Option<Vec<Value>> {
        let f = self.f;
        let mut slots: Option<Vec<Value>> = None;
        let mut blocks = vec![end];
        while at < end {
            match f.text(at) {
                ";" | "else" => at += 1,
                "{" => {
                    blocks.push(f.pair(at)?);
                    at += 1;
                }
                "}" => {
                    blocks.pop()?;
                    at += 1;
                }
                "if" => {
                    let body = control_body(f, at + 1, *blocks.last()?)?;
                    let cond = self.expression(at + 1, body, 0)?;
                    if matches!(cond.as_slice(), [Value::Constant(_)]) {
                        return None;
                    }
                    self.work = true;
                    at = body;
                }
                "return" => {
                    let stop = statement_end(f, at, *blocks.last()?);
                    let values = self.list(at + 1, stop, 0)?;
                    if values.len() != count {
                        return None;
                    }
                    if let Some(earlier) = &mut slots {
                        for (old, new) in earlier.iter_mut().zip(values) {
                            *old = join(old.clone(), new);
                        }
                    } else {
                        slots = Some(values);
                    }
                    at = stop;
                }
                _ => {
                    let stop = statement_end(f, at, *blocks.last()?);
                    let op = find(f, at, stop, &["=", ":="]);
                    if op == stop || op == at {
                        return None;
                    }
                    let values = self.list(op + 1, stop, 0)?;
                    if op - at + 1 != 2 * values.len() {
                        return None;
                    }
                    for (id, value) in (at..op).step_by(2).zip(values) {
                        if !ident(f.text(id)) || (id + 1 < op && f.text(id + 1) != ",") {
                            return None;
                        }
                        if f.text(id) != "_" {
                            // A global write, untracked address or unreachable
                            // definition cannot establish local-only effects.
                            self.graph.used(id)?;
                            self.locals.insert(id, value);
                        }
                    }
                    at = stop;
                }
            }
        }
        slots
    }

    fn list(&mut self, mut at: usize, end: usize, depth: usize) -> Option<Vec<Value>> {
        let mut result = Vec::new();
        while at < end {
            let stop = find(self.f, at, end, &[","]);
            let v = self.expression(at, stop, depth)?;
            if v.len() != 1 && (stop != end || !result.is_empty()) {
                return None;
            }
            result.extend(v);
            if result.len() > WIDTH {
                return None;
            }
            at = stop + 1;
        }
        Some(result)
    }

    fn read(&mut self, at: usize) -> Option<Value> {
        let defs = self.graph.definitions(at)?;
        self.budget = self.budget.checked_sub(defs.len())?;
        let (&first, rest) = defs.split_first()?;
        let mut origin = self.locals.get(&first)?.clone();
        for def in rest {
            origin = join(origin, self.locals.get(def)?.clone());
        }
        Some(origin)
    }

    // Calls never recurse into another function here. Substitute its formal
    // parameters with actual values in the original result-slot order.
    fn call(&mut self, at: usize, open: usize, depth: usize) -> Option<Vec<Value>> {
        let summary = if open == at + 1 {
            let id = (*self.names.get(self.f.text(at))?)?;
            self.summaries.get(id)?.as_ref()?
        } else {
            self.imported.get(&at)?.as_ref()
        };
        if !summary.reportable() || self.graph.definitions(at).is_some() {
            return None;
        }
        let args = self.list(open + 1, self.f.pair(open)?, depth + 1)?;
        if args.len() != summary.params {
            return None;
        }
        self.work = true;
        self.budget = self.budget.checked_sub(summary.slots.len())?;
        summary
            .slots
            .iter()
            .map(|slot| match slot {
                Value::Parameter(index) => args.get(*index).cloned(),
                other => Some(other.clone()),
            })
            .collect()
    }

    // Scalar operators preserve absence of side effects. Other syntax
    // (addresses, receives, selectors, closures, indirect calls) is unknown.
    fn expression(&mut self, start: usize, end: usize, depth: usize) -> Option<Vec<Value>> {
        if depth > 32 || start >= end {
            return None;
        }
        self.budget = self.budget.checked_sub(end - start)?;
        let f = self.f;
        let mut at = start;
        let mut dynamic = false;
        while at < end {
            while matches!(f.text(at), "!" | "+" | "-" | "^") {
                at += 1;
            }
            if at >= end {
                return None;
            }
            let value = f.text(at);
            let (term, next) = if value == "(" {
                let close = f.pair(at)?;
                (self.expression(at + 1, close, depth + 1)?, close + 1)
            } else if ident(value) && (f.text(at + 1) == "(" || self.imported.contains_key(&at)) {
                let open = if f.text(at + 1) == "(" {
                    at + 1
                } else {
                    at + 3
                };
                (self.call(at, open, depth)?, f.pair(open)? + 1)
            } else if matches!(value, "true" | "false")
                || value.starts_with(['"', '\'', '`'])
                || value.starts_with(|c: char| c.is_ascii_digit())
            {
                (vec![Value::Constant(value.into())], at + 1)
            } else if ident(value) {
                (vec![self.read(at)?], at + 1)
            } else {
                return None;
            };
            if at == start && next == end {
                return Some(term);
            }
            if term.len() != 1 || next > end {
                return None;
            }
            dynamic |= !matches!(term[0], Value::Constant(_));
            if next == end {
                break;
            }
            if !matches!(
                f.text(next),
                "+" | "-"
                    | "*"
                    | "/"
                    | "%"
                    | "|"
                    | "^"
                    | "<<"
                    | ">>"
                    | "=="
                    | "!="
                    | ">="
                    | "<="
                    | "<"
                    | ">"
                    | "&&"
                    | "||"
            ) || next + 1 == end
            {
                return None;
            }
            at = next + 1;
        }
        // Don't turn a folded literal expression into evidence of work.
        dynamic.then_some(vec![Value::Computed])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ineffassign::{ssa, syntax::signature};

    #[test]
    fn imported_returns_retain_their_parameter_indexes_after_substitution() {
        use super::super::imports::{Aliases, Resolver};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("go.mod"), "module example.org/test\n\ngo 1.23\n").unwrap();
        std::fs::create_dir(root.join("model")).unwrap();
        std::fs::write(
            root.join("model/f.go"),
            "package model; func Split(a,b int)(int,int,int){return b,a+1,a}",
        )
        .unwrap();
        let f = File::parse(
            r#"package p
import source "example.org/test/model"
func reorder(n int)(int,int,int){
    x,y,z:=source.Split(7,n)
    return z,y,x
}"#,
        )
        .unwrap();
        let at = f.tokens.iter().position(|t| t.text == "func").unwrap();
        let sig = signature(&f, at).unwrap();
        let fun = Function {
            file: 0,
            params: sig.params,
            body: sig.body,
            end: f.pair(sig.body).unwrap(),
        };
        let call = (fun.body + 1..fun.end)
            .find(|&i| f.text(i) == "source")
            .unwrap();
        let resolver = Resolver::new(Some(root));
        let aliases = Aliases::default();
        let imported = aliases.lookup(&resolver, &f, call).unwrap();
        assert!(Rc::ptr_eq(
            &imported,
            &aliases.lookup(&resolver, &f, call).unwrap()
        ));
        let graph = ssa(&f);
        let result = infer(
            &f,
            &fun,
            &Index::new(),
            &[],
            &Qualified::from([(call, imported)]),
            || &graph,
        )
        .unwrap();
        assert_eq!(
            result.slots,
            [
                Value::Constant("7".into()),
                Value::Computed,
                Value::Parameter(0)
            ]
        );
    }

    #[test]
    fn substitute_each_slot_through_a_reordered_tuple_and_cfg_join() {
        let f = File::parse(
            r#"package p
func split(x int, y int) (int,int,int) {return y,x+1,x}
func swap(a int,b int) (int,int,int) {
    first, middle, last := split(b,a)
    if a < 0 {last=a}
    return last,middle,first
}
func result(z int) (int,int,int) {return swap(7,z)}"#,
        )
        .unwrap();
        let graph = ssa(&f);
        let mut names = Index::new();
        let mut summaries = vec![];
        for i in 0..f.tokens.len() {
            if f.text(i) != "func" {
                continue;
            }
            let sig = signature(&f, i).unwrap();
            let fun = Function {
                file: 0,
                params: sig.params,
                body: sig.body,
                end: f.pair(sig.body).unwrap(),
            };
            let summary =
                infer(&f, &fun, &names, &summaries, &Qualified::new(), || &graph).unwrap();
            names.insert(f.text(i + 1), Some(summaries.len()));
            summaries.push(Some(summary));
        }
        use Value::{Computed, Constant, Parameter};
        assert_eq!(
            summaries[0].as_ref().unwrap().slots,
            [Parameter(1), Computed, Parameter(0)]
        );
        assert_eq!(
            summaries[1].as_ref().unwrap().slots,
            [Computed, Computed, Parameter(0)]
        );
        assert_eq!(
            summaries[2].as_ref().unwrap().slots,
            [Computed, Computed, Constant("7".into())]
        );
    }
}
