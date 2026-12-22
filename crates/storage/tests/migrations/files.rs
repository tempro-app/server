//! Every migration is a pair `NNNN_name.up.sql` + `NNNN_name.down.sql`.

use std::collections::BTreeMap;

use crate::directory;

/// What is wrong with a set of migration files (name, content). Empty when
/// every version has exactly one up and one down of the same name, both with
/// at least one statement.
fn problems(files: &[(String, String)]) -> Vec<String> {
    let mut problems = Vec::new();
    // Version -> names of its up and of its down.
    let mut pairs: BTreeMap<&str, (Vec<&str>, Vec<&str>)> = BTreeMap::new();
    for (file, content) in files {
        let Some((version, name)) = file.split_once('_') else {
            problems.push(format!("{file}: expected NNNN_name.(up|down).sql"));
            continue;
        };
        let pair = pairs.entry(version).or_default();
        if let Some(name) = name.strip_suffix(".up.sql") {
            pair.0.push(name);
        } else if let Some(name) = name.strip_suffix(".down.sql") {
            pair.1.push(name);
        } else {
            problems.push(format!("{file}: expected NNNN_name.(up|down).sql"));
        }
        if is_blank(content) {
            problems.push(format!("{file}: has no statement"));
        }
    }
    for (version, (ups, downs)) in pairs {
        if ups.len() != 1 || downs != ups {
            problems.push(format!(
                "{version}: expected one up and one down of the same name, \
                 found up {ups:?} and down {downs:?}"
            ));
        }
    }
    problems
}

/// Whether `sql` holds nothing but white space and `--` comments.
fn is_blank(sql: &str) -> bool {
    sql.lines()
        .map(str::trim)
        .all(|line| line.is_empty() || line.starts_with("--"))
}

#[test]
fn every_migration_has_an_up_and_a_down() {
    for backend in ["postgres", "sqlite"] {
        let files: Vec<(String, String)> = std::fs::read_dir(directory(backend))
            .expect("migration directory")
            .map(|entry| {
                let path = entry.expect("entry").path();
                let name = path.file_name().expect("name").to_string_lossy();
                let content = std::fs::read_to_string(&path).expect("content");
                (name.into_owned(), content)
            })
            .collect();
        assert!(!files.is_empty(), "{backend}: no migrations");
        assert_eq!(problems(&files), Vec::<String>::new(), "{backend}");
    }
}

#[test]
fn incomplete_or_blank_migrations_are_reported() {
    let count = |files: &[(&str, &str)]| {
        let files: Vec<_> = files
            .iter()
            .map(|(name, sql)| ((*name).to_owned(), (*sql).to_owned()))
            .collect();
        problems(&files).len()
    };
    let up = ("0001_a.up.sql", "CREATE TABLE a (id int);");
    let down = ("0001_a.down.sql", "-- why\nDROP TABLE a;");

    assert_eq!(count(&[up, down]), 0);
    assert_eq!(count(&[up]), 1, "no down");
    assert_eq!(count(&[down]), 1, "no up");
    assert_eq!(count(&[up, ("0001_b.down.sql", "DROP TABLE a;")]), 1);
    assert_eq!(count(&[up, down, ("0001_b.up.sql", "SELECT 1;")]), 1);
    assert_eq!(count(&[up, ("0001_a.down.sql", "")]), 1, "empty");
    assert_eq!(count(&[up, ("0001_a.down.sql", " \n-- todo\n")]), 1);
    // A plain file is not reversible, alone or next to a pair.
    assert_ne!(count(&[("0001_a.sql", "SELECT 1;")]), 0);
    assert_ne!(count(&[up, down, ("0002_b.sql", "SELECT 1;")]), 0);
    assert_ne!(count(&[("notes.txt", "x")]), 0);
}
