use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

#[derive(Debug)]
pub struct Patch {
    root: PathBuf,
    added: HashMap<PathBuf, HashSet<usize>>,
}

// Git quotes uncommon paths as C strings with octal escapes for UTF-8 bytes.
fn filename(field: &str) -> Result<String, String> {
    let name = field.split('\t').next().unwrap();
    let Some(quoted) = name.strip_prefix('"') else {
        return Ok(name.to_owned());
    };
    let mut bytes = quoted
        .strip_suffix('"')
        .ok_or("unterminated patch path")?
        .bytes();
    let mut decoded = Vec::new();
    while let Some(c) = bytes.next() {
        decoded.push(if c != b'\\' {
            c
        } else {
            match bytes.next().ok_or("missing escape")? {
                c @ (b'"' | b'\\') => c,
                b't' => b'\t',
                b'n' => b'\n',
                b'r' => b'\r',
                c @ b'0'..=b'3' => {
                    let mut n = c - b'0';
                    for _ in 0..2 {
                        let d = bytes
                            .next()
                            .filter(|b| (b'0'..=b'7').contains(b))
                            .ok_or("invalid octal path escape")?;
                        n = n * 8 + (d - b'0');
                    }
                    n
                }
                _ => return Err("invalid patch path escape".into()),
            }
        });
    }
    String::from_utf8(decoded).map_err(|_| "patch path is not UTF-8".into())
}

fn range(s: &str) -> Option<(usize, usize)> {
    let (start, count) = s.split_once(',').unwrap_or((s, "1"));
    let start: usize = start.parse().ok()?;
    let count: usize = count.parse().ok()?;
    start.checked_add(count)?;
    (start > 0 || count == 0).then_some((start, count))
}

fn header(s: &str) -> Option<(usize, usize, usize)> {
    let (numbers, _) = s.strip_prefix("@@ -")?.split_once(" @@")?;
    let (left, right) = numbers.split_once(" +")?;
    let (_, old) = range(left)?;
    let (start, new) = range(right)?;
    (old != 0 || new != 0).then_some((old, start, new))
}

impl Patch {
    fn file(&mut self, name: &str) -> Result<&mut HashSet<usize>, String> {
        let path = self.root.join(name);
        if !path.starts_with(&self.root)
            || path == self.root
            || name.contains('\0')
            || path.components().any(|c| c == Component::ParentDir)
        {
            return Err(format!("invalid patch path {name:?}"));
        }
        Ok(self.added.entry(path).or_default())
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut patch = Self {
            root: std::env::current_dir().map_err(|e| e.to_string())?,
            added: HashMap::new(),
        };
        let mut lines = text.lines().peekable();
        let mut complete = text.trim().is_empty();
        while let Some(line) = lines.next() {
            if line.starts_with("diff ") {
                complete = false;
                continue;
            }
            if line.starts_with("rename from ") || line.starts_with("copy from ") {
                let prefix = if line.starts_with("rename") {
                    "rename to "
                } else {
                    "copy to "
                };
                let name = lines
                    .next()
                    .and_then(|s| s.strip_prefix(prefix))
                    .ok_or("missing destination in patch")?;
                patch.file(&filename(name)?)?;
                complete = true;
                continue;
            }
            if line.starts_with("Binary files ")
                || line.starts_with("new mode ")
                || line.starts_with("new file mode ")
                || line.starts_with("deleted file mode ")
            {
                complete = true;
                continue;
            }
            if line.is_empty()
                || [
                    "index ",
                    "old mode ",
                    "similarity index ",
                    "dissimilarity index ",
                ]
                .iter()
                .any(|p| line.starts_with(p))
            {
                continue;
            }
            let old = filename(
                line.strip_prefix("--- ")
                    .ok_or("expected --- header in patch")?,
            )?;
            let new = filename(
                lines
                    .next()
                    .and_then(|s| s.strip_prefix("+++ "))
                    .ok_or("expected +++ header in patch")?,
            )?;
            if old.is_empty() || !lines.peek().is_some_and(|s| s.starts_with("@@ ")) {
                return Err("missing path or hunk in patch".into());
            }
            let name = if old.starts_with("a/") || old == "/dev/null" {
                new.strip_prefix("b/").unwrap_or(&new)
            } else {
                &new
            };
            let mut deleted = HashSet::new();
            let added = if name == "/dev/null" {
                &mut deleted
            } else {
                patch.file(name)?
            };
            while let Some(hunk) = lines.next_if(|s| s.starts_with("@@ ")) {
                let (mut old, mut row, mut new) = header(hunk).ok_or("invalid patch hunk range")?;
                // Counts distinguish hunk content such as "+++ text" from a file header.
                while old != 0 || new != 0 {
                    let s = lines.next().ok_or("truncated patch hunk")?;
                    match s.as_bytes().first() {
                        Some(b'-') if old > 0 => {
                            old -= 1;
                        }
                        Some(b'+') if new > 0 => {
                            added.insert(row);
                            new -= 1;
                            row += 1;
                        }
                        Some(b' ') if old > 0 && new > 0 => {
                            old -= 1;
                            new -= 1;
                            row += 1;
                        }
                        _ => return Err("patch hunk does not match its line counts".into()),
                    }
                    lines.next_if_eq(&"\\ No newline at end of file");
                }
            }
            complete = true;
        }
        if !complete {
            return Err("no complete file in patch".into());
        }
        Ok(patch)
    }

    pub fn matches(&self, path: &Path, line: usize, whole_files: bool) -> bool {
        self.added
            .get(&self.root.join(path))
            .is_some_and(|lines| whole_files || lines.contains(&line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_are_new_lines_not_context_or_headers() {
        let p = Patch::parse(concat!(
            "diff --git a/pkg/x.go b/pkg/x.go\nindex abc..def 100644\n--- a/pkg/x.go\n+++ b/pkg/x.go\n",
            "@@ -1,3 +1,4 @@ heading\n same\n-old\n+new\n+++ b/fake.go\n same\n",
            "@@ -20 +21 @@\n-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n",
        )).unwrap();
        let x = Path::new("./pkg/x.go");
        let hits: Vec<_> = (1..=21).filter(|&n| p.matches(x, n, false)).collect();
        assert_eq!(hits, [2, 3, 21]);
        assert!(p.matches(&std::env::current_dir().unwrap().join(x), 1, true));
        for other in ["x.go", "other/pkg/x.go", "fake.go"] {
            assert!(!p.matches(Path::new(other), 2, true));
        }
    }

    #[test]
    fn added_deleted_renamed_and_deletion_only_hunks() {
        let p = Patch::parse(concat!(
            "--- /dev/null\n+++ b/new.go\n@@ -0,0 +1 @@\n+ok\n",
            "--- a/gone.go\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\n",
            "--- a/less.go\n+++ b/less.go\n@@ -2 +1,0 @@\n-row\n",
            "diff --git a/x.go b/moved.go\nsimilarity index 100%\nrename from x.go\nrename to moved.go\n",
        )).unwrap();
        assert!(p.matches(Path::new("new.go"), 1, false));
        assert!(!p.matches(Path::new("gone.go"), 1, true));
        for path in ["less.go", "moved.go"] {
            assert!(!p.matches(Path::new(path), 1, false));
            assert!(p.matches(Path::new(path), 1, true));
        }
    }

    #[test]
    fn quoted_and_unprefixed_paths() {
        let p = Patch::parse(concat!(
            "--- \"a/\\344\\270\\255 x.go\"\n+++ \"b/\\344\\270\\255 x.go\"\n@@ -1 +1 @@\n-x\n+y\n",
            "--- b/main.go\tdate\n+++ b/main.go\tdate\n@@ -1 +1 @@\n-x\n+y\n",
        ))
        .unwrap();
        assert!(p.matches(Path::new("中 x.go"), 1, false));
        assert!(p.matches(Path::new("b/main.go"), 1, false));
        assert!(!p.matches(Path::new("main.go"), 1, true));
    }

    #[test]
    fn reject_broken_headers_counts_and_paths() {
        for input in [
            "not a diff",
            "+++ b/lone.go",
            "--- foo\n+++ bar",
            "--- a/a\n+++ b/b\n@@ broken @@\n",
            "--- a/a\n+++ b/b\n@@ -1 +1 @@\n-old\n",
            "--- a/a\n+++ b/b\n@@ -1 +1 @@\n-old\n+new\n+extra",
            "--- a/a\n+++ b/../x\n@@ -1 +1 @@\n-old\n+new\n",
        ] {
            assert!(Patch::parse(input).is_err(), "{input}");
        }
        assert!(
            !Patch::parse("")
                .unwrap()
                .matches(Path::new("x.go"), 1, true)
        );
    }
}
