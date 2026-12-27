use crate::{File, Finding, tags};
use std::collections::HashMap;

pub fn check(file: &File<'_>, is_api: bool, out: &mut Vec<Finding>) {
    if is_api {
        check_api(file, out);
    } else if let Some(rest) = file.import("github.com/zeromicro/go-zero/rest", "rest") {
        for (i, token) in file.tokens.iter().enumerate() {
            if token.text != rest
                || file.text(i + 1) != "."
                || file.text(i + 2) != "Route"
                || file.text(i + 3) != "{"
            {
                continue;
            }
            if i > 0 && file.text(i - 1) == "]" {
                for open in inside(file, i + 3).filter(|&j| file.text(j) == "{") {
                    check_method(file, open, out);
                }
            } else {
                check_method(file, i + 3, out);
            }
        }
    }
}

// Skip nested annotations, request/response types and handler bodies.
fn inside<'a>(file: &'a File<'_>, open: usize) -> impl Iterator<Item = usize> + 'a {
    let end = file.pair(open).unwrap_or(open);
    std::iter::successors(Some(open + 1), move |&i| {
        (i < end).then(|| file.pair(i).unwrap_or(i) + 1)
    })
    .take_while(move |&i| i < end)
}

fn check_method(file: &File<'_>, open: usize, out: &mut Vec<Finding>) {
    for i in inside(file, open) {
        if file.text(i) != "Method" || file.text(i + 1) != ":" {
            continue;
        }
        let value = file.text(i + 2);
        let method = if value.len() >= 2
            && value.starts_with(['"', '`'])
            && !value.contains('\\')
            && matches!(file.text(i + 3), "," | "}")
        {
            &value[1..value.len() - 1]
        } else if file.text(i + 3) == "."
            && matches!(file.text(i + 5), "," | "}")
            && matches!(file.text(i + 4), "MethodConnect" | "MethodTrace")
            && file.import("net/http", "http") == Some(value)
        {
            file.text(i + 4)
        } else {
            continue;
        };
        if !matches!(
            method,
            "DELETE" | "GET" | "HEAD" | "OPTIONS" | "PATCH" | "POST" | "PUT"
        ) {
            out.push(file.finding(
                i + 2,
                "ZERO003",
                format!("default go-zero router rejects method {method:?}"),
            ));
        }
    }
}

// A route, prefix or service name can span multiple tokens, e.g. /users/:user-id.
fn word<'a>(file: &'a File<'_>, start: usize) -> (&'a str, usize) {
    let Some(first) = file.tokens.get(start) else {
        return ("", start);
    };
    let mut end = first.start + first.text.len();
    let mut i = start + 1;
    while let Some(t) = file.tokens.get(i) {
        if t.start != end
            || !t
                .text
                .chars()
                .all(|c| c.is_alphanumeric() || "/-_:".contains(c))
        {
            break;
        }
        end += t.text.len();
        i += 1;
    }
    (&file.src[first.start..end], i)
}

fn prefix<'a>(file: &'a File<'_>, service: usize) -> &'a str {
    if service > 0
        && file.text(service - 1) == ")"
        && let Some(open) = file.pair(service - 1)
        && open >= 2
        && file.text(open - 2) == "@"
        && file.text(open - 1) == "server"
        && let Some(i) =
            inside(file, open).find(|&i| file.text(i) == "prefix" && file.text(i + 1) == ":")
    {
        return word(file, i + 2).0.trim_matches('"').trim();
    }
    ""
}

fn check_api(file: &File<'_>, out: &mut Vec<Finding>) {
    let mut types = HashMap::new();
    let mut services = Vec::new();
    let mut i = 0;
    while i < file.tokens.len() {
        match file.text(i) {
            "type" => {
                let mut name = i + 1;
                let end = if file.text(name) == "(" {
                    name += 1;
                    file.pair(i + 1).unwrap_or(name)
                } else {
                    name + 1
                };
                while name < end {
                    let open = name + 1 + usize::from(file.text(name + 1) == "struct");
                    if file.text(open) != "{" {
                        break;
                    }
                    types.insert(file.text(name), open);
                    name = file.pair(open).unwrap_or(open) + 1;
                }
            }
            "service" => {
                let (name, open) = word(file, i + 1);
                if file.text(open) == "{" {
                    services.push((name, prefix(file, i), open));
                }
            }
            "(" | "{" => i = file.pair(i).unwrap_or(i),
            _ => {}
        }
        i += 1;
    }

    let mut routes = HashMap::new();
    for (service, prefix, open) in services {
        let mut next = open + 1;
        for i in inside(file, open) {
            let method = file.text(i);
            if method == "@"
                && file.text(i + 1) == "handler"
                && file.pair(open) == Some(i + 3)
                && file
                    .text(i + 2)
                    .starts_with(|c: char| c == '_' || c.is_alphabetic())
            {
                out.push(file.finding(i, "ZERO004", "expected a route after @handler"));
            }
            if i < next
                || file.text(i + 1) != "/"
                || !matches!(
                    method,
                    "delete"
                        | "get"
                        | "head"
                        | "options"
                        | "patch"
                        | "post"
                        | "put"
                        | "connect"
                        | "trace"
                )
            {
                continue;
            }
            if matches!(method, "connect" | "trace") {
                out.push(file.finding(
                    i,
                    "ZERO003",
                    format!("default go-zero router rejects method {method}"),
                ));
            }
            let (route, req) = word(file, i + 1);
            next = req;
            let mut shape = String::new();
            let mut params = Vec::new();
            // goctl joins prefix and path. Group controls generated folders only.
            for part in prefix
                .split('/')
                .chain(route.split('/'))
                .filter(|s| !s.is_empty())
            {
                shape.push('/');
                if let Some(name) = part.strip_prefix(':') {
                    if params.contains(&name) {
                        out.push(file.finding(
                            i,
                            "ZERO002",
                            format!("repeated route parameter :{name} overwrites a path value"),
                        ));
                    }
                    params.push(name);
                    shape.push(':');
                } else {
                    shape.push_str(part);
                }
            }
            let first = *routes.entry((service, method, shape)).or_insert(i);
            if first != i {
                let line = file.tokens[first].line;
                out.push(file.finding(
                    i,
                    "ZERO001",
                    format!("{method} {route} conflicts with route on line {line}"),
                ));
            }
            if file.text(req) == "("
                && file.pair(req) == Some(req + 2)
                && let Some(&body) = types.get(file.text(req + 1))
            {
                check_params(file, body, req + 1, &params, out);
            }
        }
    }
}

fn check_params(file: &File<'_>, body: usize, req: usize, params: &[&str], out: &mut Vec<Finding>) {
    let mut fields = Vec::new();
    for i in inside(file, body) {
        let t = file.tokens[i];
        // Embedded types can supply path tags that are not visible here.
        if (i == body + 1 || file.tokens[i - 1].line != t.line || file.text(i - 1) == ";")
            && (t.text == "*"
                || file.text(i + 1) == "}"
                || file.text(i + 1) == ";"
                || file.tokens[i + 1].line != t.line)
        {
            return;
        }
        if t.text.starts_with('`')
            && let Some(tag) = tags::value(t.text, "path")
        {
            let mut parts = tag.split(',').map(str::trim);
            let name = parts.next().unwrap();
            if name.is_empty() {
                return;
            }
            if name != "-" {
                fields.push((
                    name.to_owned(),
                    parts.any(|p| {
                        p == "optional"
                            || matches!(
                                p.split_once('='),
                                Some(("optional" | "default" | "env", _))
                            )
                    }),
                ));
            }
        }
    }
    if let Some(name) = params
        .iter()
        .find(|&&p| !fields.iter().any(|(n, _)| p == n))
    {
        out.push(file.finding(
            req,
            "ZERO002",
            format!("{} has no path tag for :{name}", file.text(req)),
        ));
    } else if let Some((name, _)) = fields
        .iter()
        .find(|(n, optional)| !optional && !params.contains(&n.as_str()))
    {
        out.push(file.finding(
            req,
            "ZERO002",
            format!(
                "{} requires path tag {name:?} absent from route",
                file.text(req)
            ),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(src: &str, api: bool) -> Vec<&'static str> {
        let file = File::parse(src).unwrap();
        let mut out = Vec::new();
        check(&file, api, &mut out);
        out.into_iter().map(|f| f.code).collect()
    }

    #[test]
    fn service_cannot_end_with_a_dangling_handler() {
        let broken = "syntax = \"v1\"\nservice broken {\n    @handler missingRoute\n}";
        assert_eq!(codes(broken, true), ["ZERO004"]);
        assert_eq!(
            codes("service s { @handler last // no route\n}", true),
            ["ZERO004"]
        );
        let valid = r#"
            type Response {}
            service demo {
                @doc("@handler example")
                @handler ping
                get /ping returns (Response)
            }
        "#;
        assert!(codes(valid, true).is_empty());
        assert!(codes("@handler standalone", true).is_empty());
    }

    #[test]
    fn route_identity_includes_method_service_and_prefix_but_not_group_or_param_names() {
        let src = r#"
            @server(prefix: "/v1" group: first)
            service user-api {
                @handler Detail
                get /u/:id
                post /u/:id
                get /u/self
                post /get/u/self
            }
            @server(prefix: v1 group: second)
            service user-api {
                @doc("get /u/:uid")
                @handler Other
                get /u/:uid
            }
            @server(prefix: /v2)
            service user-api { get /u/:id }
            service user-api { get /u/:id }
            service other-api { get /u/:id }
        "#;
        assert_eq!(codes(src, true), ["ZERO001"]);
        assert_eq!(codes("service demo { post / post / }", true), ["ZERO001"]);
    }

    #[test]
    fn checks_only_local_requests_and_skips_embedded_fields() {
        let src = r#"
            @server(prefix: /:org)
            service demo {
                get /:id(Request) returns (Other)
                put /:name (Request)
                delete / (Request)
                patch /:id (Imported)
                get /nest/:id (Nested)
                get /ok (Other)
            }
            type (
                Request struct {
                    Org string `path:"org"`
                    Id int64 `json:"id" path:"id,options=1|2"`
                }
                Nested { Common }
            )
            type Other {
                Org string `path:"org"`
                Id string `path:"id, optional"`
            }
        "#;
        assert_eq!(codes(src, true), ["ZERO002", "ZERO002"]);
        assert_eq!(
            codes("service demo { get /:id/items/:id }", true),
            ["ZERO002"]
        );
    }

    #[test]
    fn go_routes_resolve_alias_and_skip_unrelated_or_dynamic_expressions() {
        let src = r#"
            package main
            import api "github.com/zeromicro/go-zero/rest"
            import h "net/http"
            var bad = api.Route{Method: "post"}
            var routes = []api.Route{
                {Method: "POST"},
                {Method: `TRACE`},
                {Method: h.MethodGet},
                {Method: h.MethodConnect},
                {Method: "P" + suffix},
                {Method: "GET", Handler: func() { _ = Other{Method: "test"} }},
            }
            var ignored = rest.Route{Method: "unknown"}
        "#;
        assert_eq!(codes(src, false), ["ZERO003", "ZERO003", "ZERO003"]);
        assert_eq!(codes("service demo { connect /t }", true), ["ZERO003"]);
        assert!(codes("package x; var x = rest.Route{Method: \"post\"}", false).is_empty());
    }
}
