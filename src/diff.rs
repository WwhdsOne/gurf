// Copyright 2022 The Go Authors. All rights reserved.
// Adapted from Go's src/internal/diff/diff.go. See THIRD_PARTY_NOTICES.md.
use std::{collections::HashMap, fmt::Write, path::Path};

// The longest increasing sequence of positions of lines unique on both sides.
// Keep the last candidate for each length to break ties as gofmt does.
fn anchors(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
    let mut counts = HashMap::<&str, (usize, usize, usize)>::new();
    for line in old {
        counts.entry(line).or_default().0 += 1;
    }
    for (j, line) in new.iter().enumerate() {
        let (_, count, pos) = counts.entry(line).or_default();
        *count += 1;
        *pos = j;
    }
    let mut tails: Vec<usize> = Vec::new();
    let mut matches: Vec<(usize, usize, Option<usize>)> = Vec::new();
    for (i, line) in old.iter().enumerate() {
        let (1, 1, j) = counts[line] else { continue };
        let rank = tails.partition_point(|&k| matches[k].1 < j);
        matches.push((i, j, tails[..rank].last().copied()));
        if rank == tails.len() {
            tails.push(matches.len() - 1);
        } else {
            tails[rank] = matches.len() - 1;
        }
    }
    let mut result = vec![(old.len(), new.len())];
    let mut next = tails.last().copied();
    while let Some(k) = next {
        let (i, j, prev) = matches[k];
        result.push((i, j));
        next = prev;
    }
    result.push((0, 0));
    result.reverse();
    result
}

// Report a pure insertion on the line immediately preceding it, like golangci-lint.
pub(crate) fn first_edit(old: &[&str], new: &[&str], line: usize) -> Option<usize> {
    if old == new {
        return None;
    }
    let same = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let old = &old[same..];
    let new = &new[same..];
    let (mut x, mut y) = anchors(old, new)[1];
    while x > 0 && y > 0 && old[x - 1] == new[y - 1] {
        x -= 1;
        y -= 1;
    }
    Some((line + same - usize::from(x == 0)).max(1))
}

fn emit(buf: &mut String, prefix: char, lines: &[&str]) {
    for line in lines {
        buf.push(prefix);
        buf.push_str(line);
        if !line.ends_with('\n') {
            buf.push_str("\n\\ No newline at end of file\n");
        }
    }
}

pub fn unified(path: &Path, before: &str, after: &str) -> String {
    if before == after {
        return String::new();
    }
    let path = path.to_string_lossy();
    #[cfg(windows)]
    let path = path.replace('\\', "/");
    let mut out = format!("diff {path}.orig {path}\n--- {path}.orig\n+++ {path}\n");
    let old: Vec<_> = before.split_inclusive('\n').collect();
    let new: Vec<_> = after.split_inclusive('\n').collect();
    let mut hunk = String::new();
    let mut first = (0, 0);
    let mut done = (0, 0);
    const CONTEXT: usize = 3;
    for (mut x, mut y) in anchors(&old, &new) {
        if x < done.0 {
            continue;
        }
        // Extend the anchor over adjacent equal lines, including non-unique ones.
        let (mut a, mut b) = (x, y);
        while a > done.0 && b > done.1 && old[a - 1] == new[b - 1] {
            a -= 1;
            b -= 1;
        }
        while x < old.len() && y < new.len() && old[x] == new[y] {
            x += 1;
            y += 1;
        }
        emit(&mut hunk, '-', &old[done.0..a]);
        emit(&mut hunk, '+', &new[done.1..b]);
        let same = x - a;
        let eof = x == old.len() && y == new.len();
        if !eof && (same < CONTEXT || (!hunk.is_empty() && same < 2 * CONTEXT)) {
            emit(&mut hunk, ' ', &old[a..x]);
        } else {
            if !hunk.is_empty() {
                let n = same.min(CONTEXT);
                emit(&mut hunk, ' ', &old[a..a + n]);
                let left = a + n - first.0;
                let right = b + n - first.1;
                writeln!(
                    out,
                    "@@ -{},{left} +{},{right} @@",
                    first.0 + usize::from(left > 0),
                    first.1 + usize::from(right > 0)
                )
                .unwrap();
                out.push_str(&hunk);
                hunk.clear();
            }
            if eof {
                break;
            }
            first = (x - CONTEXT, y - CONTEXT);
            emit(&mut hunk, ' ', &old[first.0..x]);
        }
        done = (x, y);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(before: &str, after: &str) -> String {
        unified(Path::new("a.go"), before, after)
    }

    #[test]
    fn unchanged_or_missing_newline() {
        assert!(diff("package p\n", "package p\n").is_empty());
        assert_eq!(
            diff(
                "package p\n\nfunc main(){}",
                "package p\n\nfunc main() {}\n"
            ),
            "diff a.go.orig a.go\n--- a.go.orig\n+++ a.go\n@@ -1,3 +1,3 @@\n package p\n \n-func main(){}\n\\ No newline at end of file\n+func main() {}\n"
        );
        assert!(diff("", "x\n").ends_with("@@ -0,0 +1,1 @@\n+x\n"));
    }

    #[test]
    fn six_common_lines_split_the_hunk() {
        let before = "package p\n\nvar a=1\nvar b = 2\nvar c = 3\nvar d = 4\nvar e = 5\nvar f = 6\nvar g = 7\nvar h=8\n";
        let after = before.replace("a=1", "a = 1").replace("h=8", "h = 8");
        assert!(diff(before, &after).ends_with(concat!(
            "@@ -1,6 +1,6 @@\n package p\n \n-var a=1\n+var a = 1\n var b = 2\n var c = 3\n var d = 4\n",
            "@@ -7,4 +7,4 @@\n var e = 5\n var f = 6\n var g = 7\n-var h=8\n+var h = 8\n"
        )));
    }

    #[test]
    fn import_order_uses_the_same_anchor_as_gofmt() {
        assert!(diff("x\na\n", "a\nx\n").ends_with("-x\n a\n+x\n"));
    }
}
