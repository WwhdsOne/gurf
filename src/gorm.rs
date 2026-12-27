use crate::{File, Finding, tags};
use std::collections::BTreeMap;

pub fn check(file: &File<'_>, out: &mut Vec<Finding>) {
    for (_, _, tag) in file.fields() {
        let literal = file.text(tag);
        if literal.contains("gorm:")
            && let Some(value) = tags::value(literal, "gorm")
        {
            check_settings(file, tag, &value, out);
        }
    }

    let Some(gorm) = file.import("gorm.io/gorm", "gorm") else {
        return;
    };
    for (i, token) in file.tokens.iter().enumerate() {
        if matches!(token.text, "Find" | "First" | "Last" | "Take")
            && file.text(i + 1) == "("
            && value_literal(file, i + 2)
            && gorm_receiver(file, i, gorm)
        {
            out.push(file.finding(
                i + 2,
                "GORM001",
                format!(
                    "pass a pointer so {} can populate the destination",
                    token.text
                ),
            ));
        }
    }
}

// Accept T{}, pkg.T{}, []T{} and []*pkg.T{}, but not expressions derived from them.
fn value_literal(file: &File<'_>, mut i: usize) -> bool {
    if file.text(i) == "[" && file.text(i + 1) == "]" {
        i += 2;
        if file.text(i) == "*" {
            i += 1;
        }
    }
    if file.text(i + 1) == "." {
        i += 2;
    }
    file.text(i + 1) == "{"
        && file
            .pair(i + 1)
            .is_some_and(|end| matches!(file.text(end + 1), ")" | ","))
}

fn gorm_receiver(file: &File<'_>, mut method: usize, gorm: &str) -> bool {
    while method >= 2 && file.text(method - 1) == "." && file.text(method - 2) == ")" {
        let Some(open) = file.pair(method - 2) else {
            return false;
        };
        if open == 0
            || !matches!(
                file.text(open - 1),
                "Where"
                    | "Model"
                    | "Table"
                    | "Order"
                    | "Limit"
                    | "Select"
                    | "Preload"
                    | "WithContext"
            )
        {
            return false;
        }
        method = open - 1;
    }
    if method < 3 || file.text(method - 1) != "." || file.text(method - 3) == "." {
        return false;
    }
    let receiver = method - 2;
    let mut i = receiver;
    while i > 1 {
        i -= 1;
        if file.text(i) == "func" {
            break;
        }
        if file.text(i) == "}" {
            i = file.pair(i).unwrap_or(i);
            continue;
        }
        if file.text(i) != file.text(receiver) || file.text(i + 1) == "." {
            continue;
        }
        // A previous closure may have had a parameter of the same name.
        let previous = file.text(i - 1);
        return match file.text(i + 1) {
            "*" if file.text(i + 2) == gorm
                && file.text(i + 3) == "."
                && file.text(i + 4) == "DB" =>
            {
                previous == "var"
                    || matches!(previous, "(" | ",")
                        && (i + 5..receiver)
                            .find(|&j| file.text(j) == "{")
                            .and_then(|open| file.pair(open))
                            .is_some_and(|end| end > receiver)
            }
            "," if !matches!(previous, "if" | "switch" | "for") => {
                file.text(i + 3) == ":="
                    && file.text(i + 4) == gorm
                    && file.text(i + 5) == "."
                    && file.text(i + 6) == "Open"
                    && file.text(i + 7) == "("
            }
            _ => false,
        };
    }
    false
}

fn check_settings(file: &File<'_>, tag: usize, value: &str, out: &mut Vec<Finding>) {
    let mut settings = BTreeMap::new();
    // GORM's ParseTagSetting joins escaped semicolons, then splits at the first colon.
    let mut parts = value.split(';');
    while let Some(part) = parts.next() {
        let mut setting = part.to_owned();
        while setting.ends_with('\\')
            && let Some(next) = parts.next()
        {
            setting.pop();
            setting.push(';');
            setting.push_str(next);
        }
        let (key, val) = setting.split_once(':').unwrap_or((&setting, &setting));
        let key = key.trim().to_ascii_lowercase();
        let numeric = matches!(
            key.as_str(),
            "size" | "precision" | "scale" | "autoincrementincrement"
        );
        if key == "-" {
            return;
        }
        if numeric
            || matches!(
                key.as_str(),
                "column" | "type" | "default" | "serializer" | "embeddedprefix"
            )
        {
            let entry = settings
                .entry(key)
                .or_insert_with(|| (val.to_owned(), numeric, false));
            if entry.0 != val {
                entry.0 = val.to_owned();
                entry.2 = true;
            }
        }
    }
    for (key, (value, numeric, overwritten)) in settings {
        if numeric && value.parse::<i64>().is_err() {
            out.push(file.finding(
                tag,
                "GORM002",
                format!("gorm {key} expects a decimal integer"),
            ));
        }
        if overwritten {
            out.push(file.finding(
                tag,
                "GORM003",
                format!("last gorm {key} overrides an earlier value"),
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
    fn only_known_db_and_direct_value_destinations() {
        let src = r#"package storage
import orm "gorm.io/gorm"
type User struct{}
func load(tx *orm.DB, other *Store) {
    tx.Where("active = ?", true).First(User{}, 1)
    tx.Find([]*User{})
    tx.Last(&User{})
    tx.Find(&[]User{})
    tx.Take(User{}.Pointer())
    tx.Find(users)
    other.Find(User{})
    other.tx.Find(User{})
    tx.Session(&orm.Session{DryRun: true}).Find(User{})
}
func local() {
    db, err := orm.Open(driver)
    if err != nil { return }
    db.Take(models.User{})
}
func shadow(tx *orm.DB) {
    if tx := other(); tx != nil { tx.First(User{}) }
}
func unrelated(tx *Store) {
    withDB(func(tx *orm.DB) { tx.First(&User{}) })
    tx.Find(User{})
    { tx, _ := orm.Open(driver); tx.First(&User{}) }
    tx.Find(User{})
}"#;
        assert_eq!(codes(src), ["GORM001", "GORM001", "GORM001"]);
    }

    #[test]
    fn map_and_pointer_variables_are_valid_destinations() {
        let src = r#"package storage
import "gorm.io/gorm"
func load(db *gorm.DB) {
    first := map[string]interface{}{}
    db.Model(&User{}).Where("name = ?", "find").First(first)
    auth := &model.Authority{}
    db.Preload("Menus").Find(auth)
    db.Model(&User{}).First(map[string]any{})
    db.WithContext(ctx).Preload("Menus").Last(model.Authority{})
}"#;
        assert_eq!(codes(src), ["GORM001"]);
    }

    #[test]
    fn only_effective_integer_settings_and_conflicting_single_values() {
        let src = r#"package storage
type Record struct {
    A string `gorm:"size:0x20"`
    B int `gorm:"PRECISION: 10;scale:2"`
    C int `gorm:"autoIncrementIncrement:1_000"`
    D string `gorm:"column:old; Column:new"`
    E string `gorm:"size:oops;SIZE:100"`
    F string `gorm:"size:-1;precision:+2;scale:00"`
    G string `gorm:"index:,length:10;index:,collate:utf8;column:g;column:g"`
    H string `gorm:"default:a:b\\;size:unrelated"`
    I string `gorm:"-;size:none"`
}"#;
        assert_eq!(
            codes(src),
            ["GORM002", "GORM002", "GORM002", "GORM003", "GORM003"]
        );
    }
}
