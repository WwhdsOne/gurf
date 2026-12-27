use crate::{File, Finding};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

mod marshal;

const JSON: &str = "encoding/json";
const XML: &str = "encoding/xml";
const YAML: &str = "gopkg.in/yaml.v3";
const TOML: &str = "github.com/BurntSushi/toml";
const MAP: &str = "github.com/mitchellh/mapstructure";
const SQL: &str = "github.com/jmoiron/sqlx";

#[derive(Clone, Copy, Default)]
enum Kind<'a> {
    Struct(&'a File<'a>, usize),
    Imported(&'a str, &'a str), // import path and receiver type (empty for packages)
    #[default]
    Unknown,
}

type Target<'a> = (&'a str, &'a str, &'a str);
type Scope<'a> = HashMap<&'a str, Kind<'a>>;

fn custom(v: &Value) -> Option<(Target<'_>, &str, usize)> {
    let (prefix, name) = v["name"].as_str()?.rsplit_once('.')?;
    let (pkg, recv) = if let Some(ty) = prefix.strip_prefix('(') {
        ty.strip_suffix(')')?
            .trim_start_matches('*')
            .rsplit_once('.')?
    } else {
        (prefix, "")
    };
    let tag = v["tag"].as_str()?;
    let pos = if v["arg-pos"].is_null() {
        0
    } else {
        usize::try_from(v["arg-pos"].as_u64()?).ok()?
    };
    (!pkg.is_empty() && !name.is_empty() && !tag.is_empty()).then_some((
        (pkg, recv, name),
        tag,
        pos,
    ))
}

pub fn warnings(settings: &Value) -> Vec<String> {
    match &settings["functions"] {
        Value::Null => vec![],
        Value::Array(a) if a.iter().all(|v| custom(v).is_some()) => vec![],
        _ => {
            vec!["musttag.functions requires a qualified name, tag and nonnegative arg-pos".into()]
        }
    }
}

fn builtin(target: Target<'_>) -> Option<(&'static str, usize)> {
    let (path, rec, name) = target;
    let tag = match path {
        JSON => "json",
        XML => "xml",
        YAML => "yaml",
        TOML => "toml",
        MAP => "mapstructure",
        SQL => "db",
        _ => return None,
    };
    let pos = match (path, rec, name) {
        (JSON | XML | YAML, "", "Marshal") | (JSON | XML, "", "MarshalIndent") => 0,
        (JSON | XML | YAML | TOML, "", "Unmarshal") => 1,
        (JSON | XML | YAML | TOML, "Encoder", "Encode")
        | (JSON | XML | YAML | TOML, "Decoder", "Decode") => 0,
        (XML, "Encoder", "EncodeElement") | (XML, "Decoder", "DecodeElement") => 0,
        (TOML, "", "Decode" | "DecodeFile") => 1,
        (TOML, "", "DecodeFS") => 2,
        (MAP, "", "Decode" | "DecodeMetadata" | "WeakDecode" | "WeakDecodeMetadata") => 1,
        (SQL, "", "Get" | "Select" | "StructScan") => 1,
        (SQL, "", "GetContext" | "SelectContext") => 2,
        (SQL, "DB" | "Tx" | "NamedStmt" | "Stmt", "Get" | "Select")
        | (SQL, "Row" | "Rows", "StructScan") => 0,
        (SQL, "DB" | "Tx" | "NamedStmt" | "Stmt" | "Conn", "GetContext" | "SelectContext") => 1,
        _ => return None,
    };
    Some((tag, pos))
}

fn parts(f: &File<'_>, open: usize, fields: bool) -> Vec<(usize, usize)> {
    let end = f.pair(open).unwrap_or(open);
    let mut spans = Vec::new();
    let mut start = open + 1;
    let mut i = start;
    while i < end {
        if f.text(i) == (if fields { ";" } else { "," }) {
            if start < i {
                spans.push((start, i));
            }
            start = i + 1;
        }
        i = f.pair(i).unwrap_or(i) + 1;
        if fields
            && i < end
            && start < i
            && f.tokens[i - 1].line < f.tokens[i].line
            && !matches!(
                f.text(i - 1),
                "," | "*" | "." | "map" | "struct" | "interface" | "func" | "chan"
            )
        {
            spans.push((start, i));
            start = i;
        }
    }
    if start < end {
        spans.push((start, end));
    }
    spans
}

fn specs(f: &File<'_>, start: usize) -> Vec<usize> {
    if f.text(start) == "(" {
        parts(f, start, true).into_iter().map(|(i, _)| i).collect()
    } else {
        vec![start]
    }
}

fn imports<'a>(f: &File<'a>) -> Scope<'a> {
    let mut scope = Scope::new();
    let mut i = 2;
    while matches!(f.text(i), "import" | ";") {
        if f.text(i) == ";" {
            i += 1;
            continue;
        }
        i += 1;
        let group = f.text(i) == "(";
        let end = if group { f.pair(i).unwrap() } else { i + 1 };
        i += usize::from(group);
        while i < end {
            if f.text(i) == ";" {
                i += 1;
                continue;
            }
            let explicit = !f.text(i).starts_with(['"', '`']);
            i += usize::from(explicit);
            let path = f.text(i).trim_matches(['"', '`']);
            let alias = if explicit {
                f.text(i - 1)
            } else {
                path.rsplit('/').next().unwrap().split('.').next().unwrap()
            };
            if !matches!(alias, "_" | ".") {
                scope.insert(alias, Kind::Imported(path, ""));
            }
            i += 1;
        }
        i += usize::from(group);
    }
    scope
}

fn types<'a>(f: &'a File<'a>, start: usize, scope: &mut Scope<'a>) {
    for i in specs(f, start) {
        if f.text(i + 1) == "struct" && f.text(i + 2) == "{" {
            scope.insert(f.text(i), Kind::Struct(f, i + 2));
        }
    }
}

#[derive(Default)]
struct Package<'a> {
    types: Scope<'a>,
    methods: HashSet<(&'a str, &'a str)>,
}

impl<'a> Package<'a> {
    fn index(&mut self, f: &'a File<'a>) {
        let mut i = 0;
        while i < f.tokens.len() {
            if f.text(i) == "type" {
                types(f, i + 1, &mut self.types);
            }
            if f.text(i) == "func" && f.text(i + 1) == "(" {
                let end = f.pair(i + 1).unwrap();
                self.methods.insert((f.text(end - 1), f.text(end + 1)));
            }
            i = f.pair(i).unwrap_or(i) + 1;
        }
    }
}

struct Context<'a> {
    f: &'a File<'a>,
    scopes: Vec<Scope<'a>>,
    package: &'a Package<'a>,
}

type Qualified = (String, String);

#[derive(Default)]
struct Summary {
    missing: bool,
    children: Vec<Qualified>,
}

// Load an imported package only when a serialization argument reaches it.
// Keep just the tag result and references so cycles don't require recursion.
struct Module {
    root: PathBuf,
    name: String,
    packages: HashMap<(String, String, bool, bool), HashMap<String, Summary>>,
}

impl Module {
    fn new(dir: &Path) -> Option<Self> {
        let abs = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        }
        .canonicalize()
        .ok()?;
        let (root, name) = crate::composites::module_root(&abs)?;
        if name.is_empty() {
            return None;
        }
        Some(Self {
            root: root.into(),
            name,
            packages: HashMap::new(),
        })
    }

    fn missing(
        &mut self,
        mut pending: Vec<Qualified>,
        tag: &str,
        name: &str,
        configured: bool,
    ) -> bool {
        let mut seen = HashSet::new();
        while let Some((path, ty)) = pending.pop() {
            let Some(rest) = path.strip_prefix(&self.name) else {
                continue;
            };
            if !seen.insert((path.clone(), ty.clone())) {
                continue;
            }
            let decode = name.starts_with("Unmarshal") || name.starts_with("Decode");
            let key = (path.clone(), tag.to_owned(), decode, configured);
            let package = self.packages.entry(key).or_insert_with(|| {
                crate::composites::package_dir(&self.root, rest)
                    .and_then(|dir| Self::read(&dir, &path, tag, name, configured))
                    .unwrap_or_default()
            });
            if let Some(summary) = package.get(&ty) {
                if summary.missing {
                    return true;
                }
                pending.extend(summary.children.iter().cloned());
            }
        }
        false
    }

    fn read(
        dir: &Path,
        path: &str,
        tag: &str,
        name: &str,
        configured: bool,
    ) -> Option<HashMap<String, Summary>> {
        let mut srcs = Vec::new();
        for src in crate::go_build::dependency_sources(dir).ok()? {
            if src.contains("struct")
                || src.contains("Marshal")
                || src.contains("Unmarshal")
                || src.contains("Scan")
            {
                srcs.push(src);
            }
        }
        let files = srcs
            .iter()
            .map(|s| File::parse(s))
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let mut package = Package::default();
        for f in &files {
            if f.text(0) != "package" || f.text(1) != files[0].text(1) {
                return None;
            }
            package.index(f);
        }
        let mut result = HashMap::new();
        // Leave named edges for the iterative walk, including recursive types.
        let defs = package.types.clone();
        for (ty, kind) in &mut package.types {
            *kind = Kind::Imported(path, ty);
        }
        for (ty, kind) in defs {
            let Kind::Struct(f, _) = kind else {
                continue;
            };
            let cx = Context {
                f,
                scopes: vec![imports(f)],
                package: &package,
            };
            let mut summary = Summary::default();
            summary.missing = cx.missing(kind, tag, name, configured, &mut summary.children);
            result.insert(ty.to_owned(), summary);
        }
        Some(result)
    }
}

impl<'a> Context<'a> {
    fn bind(&mut self, start: usize) {
        let f = self.f;
        let mut last = start;
        while f.text(last + 1) == "," {
            last += 2;
        }
        let inferred = matches!(f.text(last + 1), "=" | ":=");
        let mut begin = last + 1 + usize::from(inferred);
        let mut end = begin;
        let mut bindings = Vec::new();
        for name in (start..=last).step_by(2) {
            while !matches!(f.text(end), "" | ";" | "}" | ")" | "]" | "," | "=")
                && (end == begin || f.tokens[end - 1].line == f.tokens[end].line)
            {
                end = f.pair(end).unwrap_or(end) + 1;
            }
            let kind = if inferred && name < last && f.text(end) != "," {
                Kind::Unknown
            } else {
                self.resolve(begin, end)
            };
            bindings.push((f.text(name), kind));
            if inferred {
                begin = end + usize::from(f.text(end) == ",");
                end = begin;
            }
        }
        self.scopes.last_mut().unwrap().extend(bindings);
    }

    fn lookup(&self, name: &str) -> Kind<'a> {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name))
            .or_else(|| self.package.types.get(name))
            .copied()
            .unwrap_or_default()
    }

    // Only follow complete, unambiguous expressions. A selector on a struct
    // (e.g. json.Marshal(user.ID)) does not have the type of its parent.
    fn resolve(&self, i: usize, end: usize) -> Kind<'a> {
        self.resolve_in(self.f, i, end)
    }

    fn resolve_in(&self, f: &'a File<'a>, mut i: usize, mut end: usize) -> Kind<'a> {
        while i < end {
            match f.text(i) {
                "&" | "*" => i += 1,
                "map" if f.text(i + 1) == "[" => i += 1,
                "[" => i = f.pair(i).unwrap() + 1,
                "new" if f.text(i + 1) == "(" => i += 1,
                "(" if f.pair(i) == Some(end - 1) => {
                    i += 1;
                    end -= 1;
                }
                _ => break,
            }
        }
        let (kind, next) = match f.text(i) {
            "struct" if f.text(i + 1) == "{" => {
                (Kind::Struct(f, i + 1), f.pair(i + 1).unwrap() + 1)
            }
            n if f.text(i + 1) == "." => {
                let kind = if std::ptr::eq(f, self.f) {
                    self.lookup(n)
                } else {
                    imports(f).get(n).copied().unwrap_or_default()
                };
                let Kind::Imported(path, "") = kind else {
                    return Kind::Unknown;
                };
                let name = f.text(i + 2);
                if f.text(i + 3) == "(" && matches!(name, "NewEncoder" | "NewDecoder") {
                    (Kind::Imported(path, &name[3..]), f.pair(i + 3).unwrap() + 1)
                } else {
                    (Kind::Imported(path, name), i + 3)
                }
            }
            n if !std::ptr::eq(f, self.f) => (
                self.package.types.get(n).copied().unwrap_or_default(),
                i + 1,
            ),
            n => (self.lookup(n), i + 1),
        };
        if next == end || (f.text(next) == "{" && f.pair(next) == Some(end - 1)) {
            kind
        } else {
            Kind::Unknown
        }
    }

    fn missing(
        &self,
        root: Kind<'a>,
        tag: &str,
        name: &str,
        configured: bool,
        external: &mut Vec<Qualified>,
    ) -> bool {
        let methods = &self.package.methods;
        let mut todo = vec![root];
        let mut seen = HashSet::new();
        let decode = name.starts_with("Unmarshal") || name.starts_with("Decode");
        let prefix = if decode { "Unmarshal" } else { "Marshal" };
        let method = format!("{prefix}{}", tag.to_ascii_uppercase());
        let text = if decode {
            "UnmarshalText"
        } else {
            "MarshalText"
        };
        while let Some(kind) = todo.pop() {
            let (f, open) = match kind {
                Kind::Struct(f, open) => (f, open),
                Kind::Imported(path, name) => {
                    if !name.is_empty() {
                        external.push((path.to_owned(), name.to_owned()));
                    }
                    continue;
                }
                Kind::Unknown => continue,
            };
            if !seen.insert((std::ptr::from_ref(f), open)) {
                continue;
            }
            let ty = f.text(open.saturating_sub(2));
            if !configured
                && match tag {
                    "db" => methods.contains(&(ty, "Scan")),
                    "mapstructure" => false,
                    _ => methods.contains(&(ty, method.as_str())) || methods.contains(&(ty, text)),
                }
            {
                continue;
            }
            for (start, mut end) in parts(f, open, true) {
                let value = if f.text(end - 1).starts_with(['"', '`']) {
                    end -= 1;
                    crate::tags::value(f.text(end), tag)
                } else {
                    None
                };
                if value.as_deref() == Some("-") {
                    continue;
                }
                let mut i = start + usize::from(f.text(start) == "*");
                let embedded = i + 1 == end || f.text(i + 1) == ".";
                if embedded && f.text(i + 1) == "." {
                    i += 2;
                }
                let mut exported = false;
                loop {
                    exported |= f.text(i).starts_with(char::is_uppercase);
                    if f.text(i + 1) != "," {
                        break;
                    }
                    i += 2;
                }
                if !exported {
                    continue;
                }
                if !embedded && value.is_none() {
                    return true;
                }
                todo.push(self.resolve_in(f, if embedded { start } else { i + 1 }, end));
            }
        }
        false
    }
}

pub fn check_package(
    files: &[(&Path, File<'_>)],
    out: &mut [Vec<Finding>],
    settings: Option<&Value>,
    gosec: Option<&Value>,
) {
    let policy = gosec.and_then(marshal::Policy::new);
    let mut groups = HashMap::<_, [Vec<usize>; 2]>::new();
    for (i, (path, f)) in files.iter().enumerate() {
        if !path.extension().is_some_and(|e| e == "go")
            || f.text(0) != "package"
            || f.text(1).is_empty()
        {
            continue;
        }
        let test = path
            .file_name()
            .is_some_and(|s| s.to_string_lossy().ends_with("_test.go"));
        groups.entry((path.parent(), f.text(1))).or_default()[usize::from(test)].push(i);
    }
    // Test files see declarations in production files, never the reverse.
    for ((dir, _), group) in groups {
        let mut package = Package::default();
        let mut module = None;
        let mut external = |pending, tag: &str, name: &str, configured| {
            module
                .get_or_insert_with(|| dir.and_then(Module::new))
                .as_mut()
                .is_some_and(|m| m.missing(pending, tag, name, configured))
        };
        for batch in group {
            for &i in &batch {
                package.index(&files[i].1);
            }
            for i in batch {
                check(
                    &files[i].1,
                    &mut out[i],
                    settings,
                    policy.as_ref(),
                    &package,
                    &mut external,
                );
            }
        }
    }
}

fn check(
    f: &File<'_>,
    out: &mut Vec<Finding>,
    settings: Option<&Value>,
    policy: Option<&marshal::Policy<'_>>,
    package: &Package<'_>,
    external: &mut impl FnMut(Vec<Qualified>, &str, &str, bool) -> bool,
) {
    let global = imports(f);
    let mut configured = HashMap::new();
    for (key, tag, pos) in settings.unwrap_or(&Value::Null)["functions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(custom)
    {
        configured.insert(key, (tag, pos));
    }
    if policy.is_none()
        && configured.is_empty()
        && !global
            .values()
            .any(|v| matches!(v, Kind::Imported(JSON | XML | YAML | TOML | MAP | SQL, "")))
    {
        return;
    }
    let mut cx = Context {
        f,
        scopes: vec![global],
        package,
    };
    let mut bodies = HashMap::new();
    let mut controls = Vec::new();
    for (i, t) in f.tokens.iter().enumerate() {
        match t.text {
            "func" => {
                let mut open = i + 1;
                let mut params = Vec::new();
                if f.text(open) == "(" && f.text(f.pair(open).unwrap() + 2) == "(" {
                    params.extend(parts(f, open, false));
                    open = f.pair(open).unwrap() + 1;
                }
                if f.text(open) != "(" {
                    open += 1;
                }
                if f.text(open) == "[" {
                    open = f.pair(open).unwrap() + 1;
                }
                if f.text(open) != "(" {
                    continue;
                }
                params.extend(parts(f, open, false));
                let mut body = f.pair(open).unwrap() + 1;
                while !matches!(f.text(body), "{" | ";" | "}" | "func" | "")
                    && f.tokens[body].line == f.tokens[body - 1].line
                {
                    body = f.pair(body).filter(|&j| j > body).unwrap_or(body) + 1;
                }
                if f.text(body) == "{" {
                    let mut scope = Scope::new();
                    let mut kind = Kind::Unknown;
                    for (a, b) in params.into_iter().rev() {
                        if b > a + 1 {
                            kind = cx.resolve(a + 1, b);
                        }
                        scope.insert(f.text(a), kind);
                    }
                    bodies.insert(body, scope);
                }
            }
            "if" | "for" | "switch" if i == 0 || f.text(i - 1) != "else" => {
                cx.scopes.push(Scope::new());
                controls.push(cx.scopes.len());
            }
            "{" => cx.scopes.push(bodies.remove(&i).unwrap_or_default()),
            "}" => {
                cx.scopes.pop();
                if controls.last() == Some(&cx.scopes.len())
                    && !matches!(f.text(i + 1), "else" | "{" | ")" | "," | "." | "]")
                {
                    controls.pop();
                    cx.scopes.pop();
                }
            }
            "type" if cx.scopes.len() > 1 => types(f, i + 1, cx.scopes.last_mut().unwrap()),
            "var" => {
                for index in specs(f, i + 1) {
                    cx.bind(index);
                }
            }
            ":=" if i > 0 => {
                let mut start = i - 1;
                while start >= 2 && f.text(start - 1) == "," {
                    start -= 2;
                }
                cx.bind(start);
            }
            "." if i > 0 && f.text(i + 2) == "(" => {
                let (at, receiver) = if f.text(i - 1) == ")" {
                    let at = f.pair(i - 1).unwrap().saturating_sub(3);
                    (at, cx.resolve(at, i))
                } else if i > 1 && f.text(i - 2) == "." {
                    continue;
                } else {
                    (i - 1, cx.lookup(f.text(i - 1)))
                };
                let Kind::Imported(path, recv) = receiver else {
                    continue;
                };
                let name = f.text(i + 1);
                let key = (path, recv, name);
                if let Some(policy) = policy
                    && let Some(issue) = policy.check(&cx, at, i, key)
                {
                    out.push(issue);
                }
                if settings.is_none() {
                    continue;
                }
                let cfg = configured.get(&key);
                let Some((tag, pos)) = cfg.copied().or_else(|| builtin(key)) else {
                    continue;
                };
                let Some(&(start, end)) = parts(f, i + 2, false).get(pos) else {
                    continue;
                };
                let mut pending = Vec::new();
                if cx.missing(
                    cx.resolve(start, end),
                    tag,
                    name,
                    cfg.is_some(),
                    &mut pending,
                ) || (!pending.is_empty() && external(pending, tag, name, cfg.is_some()))
                {
                    out.push(f.finding(
                        start,
                        "MUSTTAG",
                        format!("the given struct should be annotated with the `{tag}` tag"),
                    ));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn marshal_policy_respects_custom_methods_and_field_omission() {
        let src = r#"package sample
import j "encoding/json"
type Public struct { Internal string `json:"-"` }
type Private struct { Internal string }
func (p Public) MarshalJSON() ([]byte,error) {
    return j.Marshal(Private{})
}
func write(p Public, q Private) {
    j.Marshal(p)
    j.Marshal(q)
    j.Marshal(struct{Internal string `json:"-"`}{})
    j.Marshal(Private{Internal:format()})
    j.Unmarshal(nil,&q)
}"#;
        let mut results = [Vec::new()];
        let cfg = json!({"config":{"G117":{"pattern":"^Internal$"}}});
        check_package(
            &[(Path::new("p.go"), File::parse(src).unwrap())],
            &mut results,
            None,
            Some(&cfg),
        );
        assert_eq!(
            results[0]
                .iter()
                .map(|d| (d.line, d.code))
                .collect::<Vec<_>>(),
            [(10, "G117")]
        );
    }

    fn scan(src: &str, config: Value) -> Vec<(usize, usize)> {
        let file = File::parse(src).unwrap();
        let mut results = [Vec::new()];
        check_package(
            &[(Path::new("p.go"), file)],
            &mut results,
            Some(&config),
            None,
        );
        let [out] = results;
        out.into_iter().map(|d| (d.line, d.column)).collect()
    }

    #[test]
    fn points_to_the_argument_and_follows_local_types() {
        let src = r#"package p
import j "encoding/json"
type Row struct { Name string }
type Wrap struct { Next *Wrap `json:"next"`; Rows []Row `json:"rows"` }
func f(p *Row, enc *j.Encoder) {
    j.Marshal(p)
    j.MarshalIndent(&Row{}, "", "")
    j.Unmarshal(nil, &Wrap{})
    j.NewEncoder(nil).Encode(p)
    enc.Encode(p)
    d := j.NewDecoder(nil)
    d.Decode(&p)
    var v struct { X int }
    j.Marshal(v)
    j.Marshal(struct{X int}{1})
}"#;
        assert_eq!(
            scan(src, Value::Null),
            [
                (6, 15),
                (7, 21),
                (8, 22),
                (9, 30),
                (10, 16),
                (12, 14),
                (14, 15),
                (15, 15)
            ]
        );
    }

    #[test]
    fn respects_tags_marshaler_methods_and_shadowing() {
        let src = r#"package p
import "encoding/json"
type Row struct { Name string }
type OK struct { private int; N string `json:""`; Row `json:"-"` }
type Own struct { Name string }
func (*Own) MarshalJSON() ([]byte, error) { return nil,nil }
func f() {
    v := Row{}
    { v := OK{}; json.Marshal(v) }
    json.Marshal(v.Name)
    json.Marshal(&Own{})
    json.Unmarshal(nil, &Own{})
    json.Marshal(v)
    var json Fake
    json.Marshal(Row{})
}"#;
        assert_eq!(scan(src, Value::Null), [(12, 25), (13, 18)]);
    }

    #[test]
    fn respects_grouped_bindings_and_control_scopes() {
        let src = r#"package sample
import "encoding/json"
type (
    Group struct { A, B string }
    Valid struct {
        a string
        X int `json:"x"`
    }
    Embedded struct { Group }
)
func edge(c, d *Group) {
    var (
        one, two Group
        block struct { Q string }
    )
    json.Marshal(c)
    json.Marshal(d)
    json.Marshal(one)
    json.Marshal(two)
    json.Marshal(block)
    json.Marshal(Embedded{})
    good, bad := Valid{}, Group{}
    json.Marshal(good)
    json.Marshal(bad)
    other, scalar := Group{}, 5
    json.Marshal(other)
    json.Marshal(scalar)
    var ok Valid
    if ok := (Group{}); ok.A != "" { json.Marshal(ok) }
    json.Marshal(ok)
    x := Group{}
    for _, x := range []int{1} { json.Marshal(x) }
    json.Marshal(x)
}"#;
        assert_eq!(
            scan(src, Value::Null),
            [
                (16, 18),
                (17, 18),
                (18, 18),
                (19, 18),
                (20, 18),
                (21, 18),
                (24, 18),
                (26, 18),
                (29, 51),
                (33, 18)
            ]
        );
    }

    #[test]
    fn resolves_structs_and_methods_only_in_their_package() {
        let inputs = [
            (
                "src/types.go",
                "package p; type Node struct { Next *Node `json:\"next\"`; Values []Leaf `json:\"values\"` }; type Own struct { X int }",
            ),
            (
                "src/calls.go",
                r#"package p
import "encoding/json"
func f(n *Node) {
    json.Marshal(n)
    json.Marshal(Own{})
    json.Marshal(OnlyTest{})
    json.Marshal(OnlyExternal{})
    json.Marshal(OnlyAPI{})
    json.Marshal(OnlyElsewhere{})
}"#,
            ),
            (
                "src/leaf.go",
                "package p; type Leaf struct { Name string }; func (Own) MarshalJSON() ([]byte,error) { return nil,nil }",
            ),
            (
                "src/only_test.go",
                "package p; type OnlyTest struct { X int }",
            ),
            (
                "src/x_test.go",
                r#"package p; import "encoding/json"
func test(l Leaf) { json.Marshal(l); json.Marshal(OnlyTest{}) }"#,
            ),
            (
                "src/ext_test.go",
                "package p_test; type OnlyExternal struct { X int }",
            ),
            ("src/x.api", "package p; type OnlyAPI struct { X int }"),
            (
                "other/x.go",
                "package p; type OnlyElsewhere struct { X int }",
            ),
        ];
        let files =
            inputs.map(|(path, src)| (std::path::Path::new(path), File::parse(src).unwrap()));
        let mut out = files.each_ref().map(|_| vec![]);
        check_package(&files, &mut out, Some(&Value::Null), None);
        assert_eq!(out.each_ref().map(Vec::len), [0, 1, 0, 0, 2, 0, 0, 0]);
        assert_eq!(out[1][0].line, 4);
    }

    #[test]
    fn follows_only_local_imports_and_exported_embedded_types() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        std::fs::write(dir.join("go.mod"), "module example.org/app\n").unwrap();
        for (pkg, src) in [
            ("base", "package base; type Record struct { X int }"),
            (
                "model",
                r#"package model
import "example.org/app/base"
type Row struct { base.Record }
type Wrap struct { Nested []Row `json:"nested"` }
type Valid struct { Skip *Row `json:"-"` }
type Own struct { X int }
func (Own) MarshalJSON() ([]byte,error) { return nil,nil }"#,
            ),
            ("other", "package other; type Row struct { X int }"),
        ] {
            let sub = dir.join(pkg);
            std::fs::create_dir(&sub).unwrap();
            std::fs::write(sub.join("types.go"), src).unwrap();
        }
        std::fs::write(dir.join("other/go.mod"), "module example.org/app/other\n").unwrap();
        let src = r#"package sample
import ("encoding/json"; m "example.org/app/model"; "example.org/app/other")
func f(r *m.Row){
    json.Marshal(r)
    var w m.Wrap
    json.Unmarshal(nil,&w)
    json.Marshal(m.Valid{})
    json.Marshal(m.Own{})
    json.Marshal(other.Row{})
}"#;
        let mut out = [vec![]];
        check_package(
            &[(&dir.join("src.go"), File::parse(src).unwrap())],
            &mut out,
            Some(&Value::Null),
            None,
        );
        assert_eq!(out[0].iter().map(|d| d.line).collect::<Vec<_>>(), [4, 6]);
    }

    #[test]
    fn xml_yaml_and_custom_function_positions() {
        let src = r#"package p
import ("encoding/xml"; "gopkg.in/yaml.v3"; a "encoding/asn1")
func f() {
    type User struct { Name string }
    u := new(User)
    xml.Marshal(u)
    yaml.Unmarshal(nil, u)
    a.Unmarshal(make([]byte, 2), u)
}"#;
        let settings =
            json!({"functions":[{"name":"encoding/asn1.Unmarshal","tag":"asn1","arg-pos":1}]});
        assert!(warnings(&settings).is_empty());
        assert_eq!(scan(src, settings), [(6, 17), (7, 25), (8, 34)]);
    }

    #[test]
    fn configured_functions_override_builtins_and_validate_positions() {
        let src = r#"package p
import "encoding/json"
type T struct { X int `json:"x"` }
func f(enc *json.Encoder) {
    json.Marshal(T{})
    enc.Encode(T{})
}"#;
        let settings = json!({"functions":[
            {"name":"encoding/json.Marshal","tag":"custom"},
            {"name":"(*encoding/json.Encoder).Encode","tag":"custom","arg-pos":0},
        ]});
        assert!(scan(src, Value::Null).is_empty());
        assert_eq!(scan(src, settings), [(5, 18), (6, 16)]);
        assert!(
            !warnings(
                &json!({"functions":[{"name":"encoding/json.Marshal","tag":"json","arg-pos":-1}]})
            )
            .is_empty()
        );
    }
}
