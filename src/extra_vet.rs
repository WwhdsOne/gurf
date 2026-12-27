use crate::{File, Finding};

pub fn check(file: &File<'_>, out: &mut Vec<Finding>) {
    let context = file.import("context", "context");
    printf_calls(file, |_, arg, _, target| {
        out.push(file.finding(
            arg,
            "VET.printf",
            format!("non-constant format string in call to {target}"),
        ));
    });
    let signal = file.import("os/signal", "signal");
    if context.is_none() && signal.is_none() {
        return;
    }
    for (i, token) in file.tokens.iter().enumerate() {
        if i < 3 || file.text(i - 1) != "." || file.text(i + 1) != "(" {
            continue;
        }
        match token.text {
            "Notify"
                if signal == Some(file.text(i - 2))
                    && file.text(i - 3) != "."
                    && matches!(file.text(i + 3), "," | ")")
                    && let Some(os) = file.import("os", "os")
                    && let Some(start) = function_start(file, i, true)
                    && !shadowed(file, start, i - 2, file.text(i - 2))
                    && unbuffered_signal(file, start, i, os) =>
            {
                out.push(file.finding(
                    i - 2,
                    "VET.sigchanyzer",
                    "misuse of unbuffered os.Signal channel as argument to signal.Notify",
                ));
            }
            "WithCancel" | "WithTimeout" | "WithDeadline" | "WithCancelCause"
            | "WithTimeoutCause" | "WithDeadlineCause"
                if i >= 6
                    && context == Some(file.text(i - 2))
                    && matches!(file.text(i - 3), ":=" | "=")
                    && file.text(i - 4) == "_"
                    && file.text(i - 5) == ","
                    && let Some(start) = function_start(file, i, true)
                    && !shadowed(file, start, i - 6, file.text(i - 2)) =>
            {
                out.push(file.finding(
                    i - 4,
                    "VET.lostcancel",
                    format!(
                        "the cancel function returned by context.{} should be called, not discarded, to avoid a context leak",
                        token.text
                    ),
                ));
            }
            _ => {}
        }
    }
}

// Govet and SA1006 inspect the same calls but use different source ranges.
pub(crate) fn printf_calls(file: &File<'_>, mut report: impl FnMut(usize, usize, usize, String)) {
    let testing = file.import("testing", "testing");
    let fmt = file.import("fmt", "fmt");
    let log = file.import("log", "log");
    if fmt.is_none() && testing.is_none() && log.is_none() {
        return;
    }
    for (i, tok) in file.tokens.iter().enumerate() {
        if i < 3
            || file.text(i - 1) != "."
            || file.text(i - 3) == "."
            || file.text(i + 1) != "("
            || !matches!(
                tok.text,
                "Printf"
                    | "Sprintf"
                    | "Errorf"
                    | "Logf"
                    | "Fatalf"
                    | "Skipf"
                    | "Panicf"
                    | "Fprintf"
            )
        {
            continue;
        }
        let name = file.text(i - 2);
        let Some(start) = function_start(file, i, false) else {
            continue;
        };
        let target = if fmt == Some(name)
            && matches!(tok.text, "Printf" | "Sprintf" | "Errorf" | "Fprintf")
            && !shadowed(file, start, i - 2, name)
        {
            "fmt"
        } else if log == Some(name)
            && matches!(tok.text, "Printf" | "Fatalf" | "Panicf")
            && !shadowed(file, start, i - 2, name)
        {
            "log"
        } else if let Some(alias) = testing
            && matches!(tok.text, "Errorf" | "Logf" | "Fatalf" | "Skipf")
            && testing_receiver(file, start, i - 2, alias)
        {
            "(*testing.common)"
        } else {
            continue;
        };
        let args = crate::gocritic::arguments(file, i + 1);
        let slot = usize::from(tok.text == "Fprintf");
        if args.len() != slot + 1 {
            continue;
        }
        let (a, b) = args[slot];
        if dynamic_format(file, start, a, b + 1) {
            report(i - 2, a, b, format!("{target}.{}", tok.text));
        }
    }
}

// Stop at a block boundary or any intervening use, including reassignment.
fn unbuffered_signal(file: &File<'_>, start: usize, call: usize, os: &str) -> bool {
    let name = file.text(call + 2);
    let Some(i) = (start..call - 2)
        .rev()
        .find(|&j| file.text(j) == name || matches!(file.text(j), "{" | "}"))
    else {
        return false;
    };
    file.text(i) == name
        && !shadowed(file, start, i, os)
        && file.text(i + 1) == ":="
        && file.text(i + 2) == "make"
        && file.text(i + 3) == "("
        && file.text(i + 4) == "chan"
        && file.text(i + 5) == os
        && file.text(i + 6) == "."
        && file.text(i + 7) == "Signal"
        && matches!(
            (file.text(i + 8), file.text(i + 9), file.text(i + 10)),
            (")", _, _) | (",", "0", ")")
        )
}

// Imports can be shadowed outside a closure. Test parameters belong to its own signature.
fn function_start(file: &File<'_>, mut i: usize, outer: bool) -> Option<usize> {
    let mut in_body = false;
    let mut start = None;
    while i > 0 {
        i -= 1;
        match file.text(i) {
            "}" => i = file.pair(i)?,
            "{" => in_body = true,
            "func" if !in_body && start.is_none() => continue,
            "func" if !in_body => break,
            "func" if !outer => return Some(i),
            "func" => {
                start = Some(i);
                in_body = false;
            }
            _ => {}
        }
    }
    start
}

fn shadowed(file: &File<'_>, start: usize, end: usize, name: &str) -> bool {
    (start..end).any(|j| file.text(j) == name && file.text(j + 1) != "." && file.text(j - 1) != ".")
}

fn testing_receiver(file: &File<'_>, start: usize, receiver: usize, alias: &str) -> bool {
    let name = file.text(receiver);
    if file.text(receiver - 1) == "." {
        return false;
    }
    let Some(i) = (start..receiver).find(|&j| file.text(j) == name) else {
        return false;
    };
    let ptr = file.text(i + 1) == "*";
    let package = i + 1 + usize::from(ptr);
    matches!(file.text(i - 1), "(" | "," | "var")
        && file.text(package) == alias
        && file.text(package + 1) == "."
        && matches!(
            (ptr, file.text(package + 2)),
            (true, "T" | "B" | "F") | (false, "TB")
        )
        && !shadowed(file, package + 3, receiver, name)
}

// Go 1.24+ printf: a single format argument. A call with one argument could be
// a constant conversion, so only recognize known functions and zero-arg calls.
fn dynamic_format(file: &File<'_>, start: usize, arg: usize, end: usize) -> bool {
    let mut dynamic = false;
    let mut i = arg;
    while i < end {
        match file.text(i) {
            "," => return dynamic && i + 1 == end,
            "(" | "[" | "{" => {
                dynamic |= file.text(i) == "("
                    && (file.text(i + 1) == ")"
                        || matches!(file.text(i - 1), "Sprint" | "Sprintf" | "Sprintln")
                            && file.text(i - 2) == "."
                            && file.import("fmt", "fmt") == Some(file.text(i - 3)));
                i = file.pair(i).unwrap_or(i);
            }
            name if name.starts_with(char::is_alphabetic) && file.text(i - 1) != "." => {
                dynamic |= local_variable(file, start, arg, name);
            }
            _ => {}
        }
        i += 1;
    }
    dynamic
}

fn local_variable(file: &File<'_>, start: usize, mut i: usize, name: &str) -> bool {
    while i > start + 1 {
        i -= 1;
        if file.text(i) == "}" {
            i = file.pair(i).unwrap_or(i);
        } else if file.text(i) == name {
            if file.text(i - 1) == "const" {
                return false;
            }
            if file.text(i - 1) == "var"
                || file.text(i + 1) == ":="
                || file.text(i + 1) == "," && file.text(i + 3) == ":="
                || matches!(file.text(i - 1), "(" | ",")
                    && file.text(i + 1) == "string"
                    && matches!(file.text(i + 2), ")" | ",")
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn findings(src: &str) -> Vec<(&'static str, usize, usize)> {
        let file = File::parse(src).unwrap();
        let mut out = Vec::new();
        check(&file, &mut out);
        out.into_iter()
            .map(|f| (f.code, f.line, f.column))
            .collect()
    }

    #[test]
    fn discarded_cancel_is_reported_at_the_blank_identifier() {
        let src = r#"package p
import c "context"
var permanent, _ = c.WithCancel(c.Background())
func f(parent c.Context) {
    ctx, _ := c.WithCancel(parent)
    stmt.Context, _ = c.WithTimeout(ctx, d)
    var child, _ = c.WithDeadlineCause(ctx, d, e)
    ctx, cancel := c.WithTimeout(ctx, d)
    defer cancel()
    _, _ = other.WithCancel(ctx)
    c := other
    ctx, _ = c.WithDeadline(ctx, d)
    go func() { ctx, _ = c.WithCancel(ctx) }()
}"#;
        assert_eq!(
            findings(src),
            [
                ("VET.lostcancel", 5, 10),
                ("VET.lostcancel", 6, 19),
                ("VET.lostcancel", 7, 16),
            ]
        );
    }

    #[test]
    fn testing_format_requires_a_dynamic_single_argument() {
        let src = r#"package p
import tt "testing"
const title = "title"
func helper(t *tt.T, msg string) {
    t.Errorf("failed: " + err.Error())
    t.Fatalf(err.Error())
    t.Logf(msg)
    t.Logf(title + "ok")
    t.Logf(string('x'))
    t.Logf("%s", msg)
    logger.Errorf(err.Error())
    t.Run("child", func(t *tt.T) {
        for key, value := range fields {
            t.Logf(key)
            t.Logf(value)
        }
    })
}
func shadow(t *tt.T) {
    if t := other(); t != nil { t.Logf(err.Error()) }
}"#;
        assert_eq!(
            findings(src),
            [
                ("VET.printf", 5, 14),
                ("VET.printf", 6, 14),
                ("VET.printf", 7, 12),
                ("VET.printf", 14, 20),
                ("VET.printf", 15, 20),
            ]
        );
    }

    #[test]
    fn ignores_out_of_scope_variables_and_checks_fmt_calls() {
        let src = r#"package p
import ("testing"; f "fmt")
const title = "fixed"
func helper(t testing.TB) {
    { title := f.Sprint(value); use(title) }
    t.Logf(title)
    t.Logf(f.Sprintf("result=%s", value))
    t.Logf(f.Sprintf("result=%s", value), other)
}"#;
        assert_eq!(findings(src), [("VET.printf", 7, 12)]);
    }

    #[test]
    fn notify_needs_a_buffer_on_the_same_channel() {
        let src = r#"package p
import (sys "os"; sig "os/signal")
func subscribe() {
    go func() {
        c := make(chan sys.Signal)
        sig.Notify(c, sys.Interrupt)
    }()
    z := make(chan sys.Signal, 0)
    sig.Notify(z)
    b := make(chan sys.Signal, 1)
    sig.Notify(b)
    d := make(chan sys.Signal)
    d = make(chan sys.Signal, 2)
    sig.Notify(d)
    e := make(chan sys.Signal)
    { e := make(chan sys.Signal, 3); sig.Notify(e) }
    f := make(chan sys.Signal)
    other.sig.Notify(f)
    sig := other
    sig.Notify(f)
}"#;
        assert_eq!(
            findings(src),
            [("VET.sigchanyzer", 6, 9), ("VET.sigchanyzer", 9, 5)]
        );
    }
}
