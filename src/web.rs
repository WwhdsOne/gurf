use crate::{File, Finding};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Gin,
    Fiber2,
    Fiber3,
    Fiber3Group,
}

struct Router<'a> {
    kind: Kind,
    routes: HashSet<(&'a str, &'a str)>,
}

impl Router<'_> {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            routes: HashSet::new(),
        }
    }
}

// Methods covered by Gin's Any across versions. QUERY was added in v1.13.
const ANY_METHODS: &[&str] = &[
    "GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "CONNECT", "TRACE",
];

type Block<'a> = HashMap<&'a str, Router<'a>>;

// No decoding guesses: escaped strings and computed paths are left to Go.
fn literal(raw: &str) -> Option<&str> {
    raw.strip_prefix('`')
        .and_then(|s| s.strip_suffix('`'))
        .or_else(|| {
            raw.strip_prefix('"')?
                .strip_suffix('"')
                .filter(|s| !s.contains('\\'))
        })
}

// Top-level call arguments only. A handler body can contain arbitrary commas.
fn arguments(file: &File<'_>, open: usize) -> Vec<(usize, usize)> {
    let end = file.pair(open).unwrap_or(open);
    let mut args = Vec::new();
    let mut start = open + 1;
    let mut i = start;
    while i < end {
        match file.text(i) {
            "(" | "[" | "{" => i = file.pair(i).unwrap_or(i),
            "," => {
                args.push((start, i));
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < end {
        args.push((start, end));
    }
    args
}

fn enter_block<'a>(
    file: &'a File<'_>,
    brace: usize,
    imports: &HashMap<&str, Kind>,
    parent: &Block<'a>,
) -> Block<'a> {
    let close = brace.saturating_sub(1);
    let close = if file.text(close) == "error" {
        close.saturating_sub(1)
    } else {
        close
    };
    let mut open = file.pair(close).unwrap_or(0);
    if open > 0 && file.text(open - 1) == ")" {
        open = file.pair(open - 1).unwrap_or(0); // Named results after parameters.
    }
    let function = file.text(close) == ")"
        && open > 0
        && (file.text(open - 1) == "func"
            || (open >= 2 && matches!(file.text(open - 2), "func" | ")")));
    if !function {
        // Inherit receiver types, never registrations across mutually exclusive branches.
        return parent
            .iter()
            .map(|(&name, r)| (name, Router::new(r.kind)))
            .collect();
    }
    let mut block = Block::new();
    let mut names = Vec::new();
    for (start, end) in arguments(file, open) {
        names.push(file.text(start));
        if end == start + 1 {
            continue; // e.g. private, public *gin.RouterGroup
        }
        let ptr = file.text(start + 1) == "*";
        let package = start + 1 + usize::from(ptr);
        if end == package + 3 && file.text(package + 1) == "." {
            let kind = match (imports.get(file.text(package)), ptr, file.text(package + 2)) {
                (Some(Kind::Gin), true, "Engine" | "RouterGroup") => Some(Kind::Gin),
                (Some(Kind::Fiber2), true, "App") | (Some(Kind::Fiber2), false, "Router") => {
                    Some(Kind::Fiber2)
                }
                (Some(Kind::Fiber3), true, "App") => Some(Kind::Fiber3),
                (Some(Kind::Fiber3), false, "Router") => Some(Kind::Fiber3Group),
                _ => None,
            };
            if let Some(kind) = kind {
                for name in &names {
                    block.insert(*name, Router::new(kind));
                }
            }
        }
        names.clear();
    }
    block
}

// Keep a token range only for a whole literal, never a prefix of a larger expression.
fn local_literal(file: &File<'_>, start: usize) -> Option<(usize, usize)> {
    let last = if file.text(start) == "func" && file.text(start + 1) == "(" {
        let result = file.pair(start + 1)? + 1;
        let body = result + usize::from(file.text(result) == "error");
        if file.text(body) != "{" {
            return None;
        }
        file.pair(body)?
    } else {
        literal(file.text(start))?;
        start
    };
    let tok = file.tokens[last];
    if let Some(next) = file.tokens.get(last + 1)
        && !matches!(next.text, ";" | "}")
        && !file.src[tok.start + tok.text.len()..next.start].contains('\n')
    {
        return None;
    }
    Some((start, last + 1))
}

type Locals<'a> = HashMap<&'a str, (usize, (usize, usize))>;

fn bind<'a>(
    file: &'a File<'_>,
    op: usize,
    imports: &HashMap<&str, Kind>,
    block: &mut Block<'a>,
    locals: &mut Locals<'a>,
    close: usize,
) {
    let mut first = op - 1;
    while first >= 2 && file.text(first - 1) == "," {
        first -= 2;
    }
    // Invalidate even on a conditional write in a child block or a tuple assignment.
    for lhs in (first..op).step_by(2) {
        let name = file.text(lhs);
        let old = locals.remove(name);
        if op == first + 1
            && file.text(op) == ":="
            && name != "_"
            && old.is_none_or(|(until, _)| until < op)
            && first > 0
            && (matches!(file.text(first - 1), "{" | ";")
                || file.tokens[first - 1].line < file.tokens[first].line)
            && let Some(value) = local_literal(file, op + 1)
        {
            locals.insert(name, (close, value));
        }
    }
    let mut rhs = op + 1;
    for lhs in (first..op).step_by(2) {
        let name = file.text(lhs);
        if name != "_" && (lhs == 0 || file.text(lhs - 1) != ".") {
            let base = file.text(rhs);
            let kind = match file.text(rhs + 2) {
                "New" => imports.get(base).copied(),
                "Default" if imports.get(base) == Some(&Kind::Gin) => Some(Kind::Gin),
                "Group" => block.get(base).map(|router| match router.kind {
                    Kind::Fiber3 => Kind::Fiber3Group,
                    kind => kind,
                }),
                _ => None,
            };
            block.remove(name);
            if let Some(kind) = kind
                && file.text(rhs + 1) == "."
                && file.text(rhs + 3) == "("
                && file
                    .pair(rhs + 3)
                    .is_some_and(|end| file.text(end + 1) != "." || file.text(end + 2) == "Use")
            {
                block.insert(name, Router::new(kind));
            }
        }
        if lhs + 2 >= op {
            break;
        }
        // Advance one expression, skipping commas inside calls and composite literals.
        while !matches!(file.text(rhs), "" | "," | ";" | ")" | "]" | "}") {
            let end = file.pair(rhs).unwrap_or(rhs);
            rhs = end + 1;
            if file
                .tokens
                .get(rhs)
                .is_none_or(|t| t.line != file.tokens[end].line)
            {
                break;
            }
        }
        if file.text(rhs) != "," {
            break;
        }
        rhs += 1;
    }
}

pub fn check(file: &File<'_>, out: &mut Vec<Finding>) {
    let mut imports = HashMap::new();
    for (path, name, kind) in [
        ("github.com/gin-gonic/gin", "gin", Kind::Gin),
        ("github.com/gofiber/fiber/v2", "fiber", Kind::Fiber2),
        ("github.com/gofiber/fiber/v3", "fiber", Kind::Fiber3),
    ] {
        if let Some(alias) = file.import(path, name) {
            imports.insert(alias, kind);
        }
    }
    if imports.is_empty() {
        return;
    }
    let mut scopes = vec![(Block::new(), file.tokens.len())];
    let mut locals = Locals::new();
    for (i, token) in file.tokens.iter().enumerate() {
        let name = token.text;
        if name == "{" {
            scopes.push((
                enter_block(file, i, &imports, &scopes.last().unwrap().0),
                file.pair(i).unwrap(),
            ));
            continue;
        }
        if name == "}" {
            scopes.pop();
            continue;
        }
        if name == "_" || (i > 0 && file.text(i - 1) == ".") {
            continue;
        }
        let (block, close) = scopes.last_mut().unwrap();
        if name == "&" {
            locals.remove(file.text(i + 1));
        }
        if name == "+=" && i > 0 {
            locals.remove(file.text(i - 1));
        }
        if matches!(name, "case" | "default") {
            locals.retain(|_, (until, _)| until != close);
            for router in block.values_mut() {
                router.routes.clear();
            }
        }
        if i > 0 && matches!(name, ":=" | "=") {
            bind(file, i, &imports, block, &mut locals, *close);
            continue;
        }
        if file.text(i + 1) != "." || file.text(i + 3) != "(" {
            continue;
        }
        let Some(router) = block.get_mut(name) else {
            continue;
        };
        let method = file.text(i + 2);
        let mut args = arguments(file, i + 3);
        for arg in &mut args {
            if arg.1 == arg.0 + 1
                && let Some((until, value)) = locals.get(file.text(arg.0))
                && until == close
            {
                *arg = *value;
            }
        }
        let string =
            |&(a, b): &(usize, usize)| (b == a + 1).then(|| literal(file.text(a))).flatten();
        if router.kind == Kind::Gin {
            let (verb, path) = match method {
                "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS" | "QUERY"
                | "Any" => (method, args.first()),
                "Handle" => {
                    let Some(verb) = args.first().and_then(string) else {
                        continue;
                    };
                    if verb.is_empty() || !verb.bytes().all(|b| b.is_ascii_uppercase()) {
                        out.push(file.finding(
                            args[0].0,
                            "GIN002",
                            "Gin Handle expects an uppercase ASCII method",
                        ));
                        continue;
                    }
                    (verb, args.get(1))
                }
                _ => continue,
            };
            let Some(path) = path.and_then(string) else {
                continue;
            };
            let verbs = if verb == "Any" {
                ANY_METHODS
            } else {
                std::slice::from_ref(&verb)
            };
            let mut duplicate = false;
            for &method in verbs {
                duplicate |= !router.routes.insert((method, path));
            }
            if duplicate {
                out.push(file.finding(
                    i + 2,
                    "GIN001",
                    format!("duplicate Gin route {verb} {path} on {name}"),
                ));
            }
            continue;
        }
        // Fiber deliberately permits multiple registrations of the same route.
        let skip = match method {
            "Use" => 0,
            "Get" | "Head" | "Post" | "Put" | "Patch" | "Delete" | "Connect" | "Options"
            | "Trace" | "All" => 1,
            "Add" => 2,
            _ => continue,
        };
        if method == "Use" && args.iter().filter_map(string).count() > 1 {
            out.push(file.finding(
                i + 2,
                "FIBER002",
                "pass multiple Fiber Use prefixes in one []string",
            ));
        } else if (args.len() <= skip
            || (method == "Use" && args.len() == 1 && string(&args[0]).is_some()))
            && !(method == "Use" && router.kind == Kind::Fiber3Group)
        {
            out.push(file.finding(i + 2, "FIBER001", "Fiber registration requires a handler"));
        }
        for &(start, end) in args.iter().skip(skip) {
            if file.text(start) != "func" || file.text(start + 1) != "(" {
                continue;
            }
            let Some(close) = file.pair(start + 1) else {
                continue;
            };
            let body = close + 1 + usize::from(file.text(close + 1) == "error");
            if file.text(body) != "{"
                || file.pair(body) != Some(end - 1)
                || close < start + 5
                || file.text(close - 1) != "Ctx"
                || file.text(close - 2) != "."
            {
                continue;
            }
            let ptr = file.text(close - 4) == "*";
            let expected = match imports.get(file.text(close - 3)) {
                Some(Kind::Fiber2) if !ptr => "*fiber.Ctx",
                Some(Kind::Fiber3) if ptr => "fiber.Ctx",
                _ => continue,
            };
            out.push(file.finding(
                close - 3,
                "FIBER003",
                format!("Fiber handler expects {expected}"),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(src: &str) -> Vec<&'static str> {
        let file = File::parse(src).unwrap();
        let mut out = Vec::new();
        check(&file, &mut out);
        out.into_iter().map(|f| f.code).collect()
    }

    #[test]
    fn gin_registration_uses_verb_block_and_receiver() {
        let src = r#"package demo
import g "github.com/gin-gonic/gin"
func setup(r *g.Engine) {
    r.GET("/x", h)
    r.POST("/x", h)
    r.Handle("GET", `/x`, h)
    r.Handle("get", "/y", h)
    r.Handle("CUSTOM", "/y", h)
    a := r.Group("/a")
    b := r.Group("/b")
    a.GET("/x", h)
    b.GET("/x", h)
    a.GET("/x", h)
    r = g.Default()
    r.GET("/x", h)
    r.GET("/x" + extra, h)
    other.r.GET("/x", h)
    if enabled { r.GET("/z", h) } else { r.GET("/z", alt) }
    unrelated := server.New()
    unrelated.Handle("get", "/y", h)
}
func another() {
    r := g.New()
    r.GET("/x", h)
    r.GET("/x", h)
    r.Any("/status", h)
    r.Handle("CUSTOM", "/status", h)
    r.POST("/status", h)
}"#;
        assert_eq!(
            codes(src),
            ["GIN001", "GIN002", "GIN001", "GIN001", "GIN001"]
        );
    }

    #[test]
    fn grouped_receivers_inherit_types_but_not_other_branches_routes() {
        let src = r#"package demo
import (
    "github.com/gin-gonic/gin"
    "github.com/gofiber/fiber/v3"
)
func (s *Server) setup(private, public *gin.RouterGroup) (out gin.IRoutes) {
    users := private.Group("user").Use(logger())
    {
        users.GET("profile", h)
        users.GET("profile", other)
    }
    switch env {
    case "dev": public.GET("/", h)
    default: public.GET("/", other)
    }
    if enabled { public.GET("/a", h) } else { public.GET("/a", other) }
    return public
}
func setup(app fiber.Router) error {
    auth := app.Group("/auth")
    auth.Post("/login", func(c *fiber.Ctx) error { return nil })
    return nil
}"#;
        assert_eq!(codes(src), ["GIN001", "FIBER003"]);
    }

    #[test]
    fn same_block_literals_reach_gin_and_fiber_routes() {
        let src = r#"package demo
import (
    "github.com/gin-gonic/gin"
    "github.com/gofiber/fiber/v3"
)
func demo(r *gin.Engine, app *fiber.App) {
    path := "/x"
    r.GET(path, h)
    r.GET(path, h)
    broken := func(c *fiber.Ctx) error { return nil }
    app.Get("/x", broken)
    good := func(c fiber.Ctx) error { return nil }
    app.Get("/y", good)
}"#;
        assert_eq!(codes(src), ["GIN001", "FIBER003"]);
    }

    #[test]
    fn local_resolution_stops_at_writes_shadowing_and_nonliteral_expressions() {
        let src = r#"package demo
import (
    "github.com/gin-gonic/gin"
    "github.com/gofiber/fiber/v3"
)
func demo(r *gin.Engine, app *fiber.App) {
    path := "/x"
    r.GET(path, h)
    if cond { path = "/other" }
    r.GET(path, h)
    name := "/x" + suffix
    r.GET(name, h)
    p := "/x"
    p += "/y"
    r.GET(p, h)
    broken := func(c *fiber.Ctx) error { return nil }
    if cond { broken = another }
    app.Get("/x", broken)
    alt := func(c *fiber.Ctx) error { return nil }
    { alt := valid; app.Get("/x", alt) }
    other := "/x"
    { other := dynamic(); r.GET(other, h) }
    third := "/x"
    third, _ = getPath()
    r.GET(third, h)
    path2 := "/x"
    rewrite(&path2)
    r.GET(path2, h)
}"#;
        assert!(codes(src).is_empty());
    }

    #[test]
    fn multiple_assignments_match_each_receiver_to_its_own_constructor() {
        let src = r#"package demo
import "github.com/gofiber/fiber/v3"
func setup() {
    app, mem := fiber.New(), memory.New()
    raw, err := mem.Get(string(store.storageKey(id)))
    app.Get("/missing")
    other, second := memory.New(options(a, b)), fiber.New()
    other.Get(key)
    second.Use("/missing")
}"#;
        let mut out = Vec::new();
        check(&File::parse(src).unwrap(), &mut out);
        assert_eq!(
            out.iter().map(|f| (f.code, f.line)).collect::<Vec<_>>(),
            [("FIBER001", 6), ("FIBER001", 9)]
        );
    }

    #[test]
    fn fiber_missing_handlers_and_multiple_prefixes() {
        let src = r#"package demo
import "github.com/gofiber/fiber/v2"
func setup() {
    app := fiber.New()
    app.Get("/x", middleware)
    app.Get("/x", handler)
    app.Get("/x")
    app.Use()
    app.Use("/api")
    app.Use("/a", "/b", h)
    app.Use([]string{"/a", "/b"}, h)
    app.Use(func(c *fiber.Ctx) error { return c.Next() })
    app.Use(func(c fiber.Ctx) error { return nil })
    app.Get("/", handlers...)
}"#;
        assert_eq!(
            codes(src),
            ["FIBER001", "FIBER001", "FIBER001", "FIBER002", "FIBER003"]
        );
    }

    #[test]
    fn fiber_v3_accepts_adapters_and_sub_apps() {
        let src = r#"package demo
import f "github.com/gofiber/fiber/v3"
func setup(app *f.App) {
    app.Get("/x", func(c f.Ctx) { c.Status(204) })
    app.Use("/app", f.New())
    app.Get("/", func(w http.ResponseWriter, r *http.Request) {})
    app.Get("/y", middleware, func(c *f.Ctx) error { return nil })
    app.Use("/a", "/b", h)
    app.Use("/api")
    grp := app.Group("/g")
    grp.Use("/nested")
    grp.Get("/wrong", func(*f.Ctx) error { return nil })
}"#;
        assert_eq!(codes(src), ["FIBER003", "FIBER002", "FIBER001", "FIBER003"]);
    }
}
