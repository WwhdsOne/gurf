use crate::{File, Finding};
use serde_json::Value;

pub fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let max = settings["max"].as_i64().unwrap_or(10);
    for (at, t) in f.tokens.iter().enumerate() {
        if t.text != "interface" || f.text(at + 1) != "{" {
            continue;
        }
        let end = f.pair(at + 1).unwrap();
        let mut i = at + 2;
        let mut count = 0;
        // An embedded type or an entire type union is one field. Skip
        // nested signatures so their parameters do not count as methods.
        while i < end {
            if f.text(i) == ";" {
                i += 1;
                continue;
            }
            count += 1;
            while i < end && f.text(i) != ";" {
                let last = f.pair(i).filter(|&j| j > i).unwrap_or(i);
                i = last + 1;
                if f.tokens[i].line > f.tokens[last].line
                    && (matches!(f.text(last), ")" | "]" | "}")
                        || crate::errcheck::syntax::ident(f.text(last))
                            && !matches!(
                                f.text(last),
                                "struct" | "interface" | "map" | "chan" | "func"
                            ))
                {
                    break;
                }
            }
        }
        if count > max {
            out.push(f.finding(
                at,
                "INTERFACEBLOAT",
                format!("the interface has more than {max} methods: {count}"),
            ));
        }
    }
}

pub fn warnings(_settings: &Value) -> Vec<String> {
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn counts_list_entries_not_expanded_sets_or_parameters() {
        let src = "package p\ntype T interface { A; B; Run(x,y string) (int,error) }\ntype C interface { ~int |\n ~int64; String() string }\nfunc f(v interface { A();B();C() }){}";
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &mut out, &json!({"max":2}));
        assert_eq!(
            out.iter().map(|r| (r.line, r.column)).collect::<Vec<_>>(),
            [(2, 8), (5, 10)]
        );
        assert_eq!(out[0].message, "the interface has more than 2 methods: 3");
    }

    #[test]
    fn default_maximum_is_inclusive() {
        for n in [10, 11] {
            let mut src = "package p; type Group interface{".to_owned();
            for i in 0..n {
                src += &format!("F{i}()\n");
            }
            src.push('}');
            let mut out = vec![];
            check(&File::parse(&src).unwrap(), &mut out, &Value::Null);
            assert_eq!(out.len(), usize::from(n > 10));
        }
    }
}
