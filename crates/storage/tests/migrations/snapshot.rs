//! A comparable description of a database schema: one line per object.
//!
//! Lines are read from the catalogs, so objects of future migrations appear
//! without changing this file. Left out on purpose:
//!
//! - `_sqlx_migrations`, the bookkeeping table.
//! - PostgreSQL extensions and their members, and roles: downs keep them
//!   because they may predate the migration that needs them.
//! - The order of columns: a down that adds back a dropped column can only
//!   append it.

use std::collections::BTreeSet;

use sqlx::{PgConnection, SqliteConnection};

pub(crate) type Snapshot = BTreeSet<String>;

/// Fails with the differing lines only.
#[track_caller]
pub(crate) fn assert_same(expected: &Snapshot, actual: &Snapshot, context: &str) {
    let missing: Vec<_> = expected.difference(actual).collect();
    let unexpected: Vec<_> = actual.difference(expected).collect();
    assert!(
        missing.is_empty() && unexpected.is_empty(),
        "{context}: the schema differs\nmissing: {missing:#?}\nunexpected: {unexpected:#?}"
    );
}

// ------------------------------------------------------------ PostgreSQL

/// Prefixes a query with `rel`: the tables, views and sequences of the user.
macro_rules! with_rel {
    ($select:literal) => {
        concat!(
            "WITH rel AS (
                SELECT c.*, format('%I.%I', n.nspname, c.relname) AS name
                FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                WHERE c.relkind IN ('r', 'p', 'v', 'm', 'S', 'f')
                  AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
                  AND c.relname <> '_sqlx_migrations'
                  AND NOT EXISTS (SELECT FROM pg_depend d WHERE d.deptype = 'e'
                      AND d.classid = 'pg_class'::regclass AND d.objid = c.oid)
            ) ",
            $select
        )
    };
}

/// Prefixes a query with `fun`: the functions and procedures of the user.
macro_rules! with_fun {
    ($select:literal) => {
        concat!(
            "WITH fun AS (
                SELECT p.*, p.oid::regprocedure::text AS name
                FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
                WHERE p.prokind <> 'a'
                  AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
                  AND NOT EXISTS (SELECT FROM pg_depend d WHERE d.deptype = 'e'
                      AND d.classid = 'pg_proc'::regclass AND d.objid = p.oid)
            ) ",
            $select
        )
    };
}

const POSTGRES_QUERIES: &[&str] = &[
    with_rel!(
        "SELECT format('relation %s kind=%s persistence=%s owner=%s rls=%s force_rls=%s options=%s %s',
             name, relkind, relpersistence, pg_get_userbyid(relowner), relrowsecurity,
             relforcerowsecurity, reloptions,
             CASE WHEN relkind IN ('v', 'm') THEN pg_get_viewdef(oid) END)
         FROM rel"
    ),
    with_rel!(
        "SELECT format('column %s.%I %s notnull=%s default=%s identity=%s generated=%s collation=%s',
             name, a.attname, format_type(a.atttypid, a.atttypmod), a.attnotnull,
             pg_get_expr(d.adbin, d.adrelid), a.attidentity, a.attgenerated,
             a.attcollation::regcollation)
         FROM rel JOIN pg_attribute a ON a.attrelid = rel.oid
         LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
         WHERE a.attnum > 0 AND NOT a.attisdropped"
    ),
    with_rel!(
        "SELECT format('sequence %s %s start=%s increment=%s min=%s max=%s cycle=%s', name,
             s.seqtypid::regtype, s.seqstart, s.seqincrement, s.seqmin, s.seqmax, s.seqcycle)
         FROM rel JOIN pg_sequence s ON s.seqrelid = rel.oid"
    ),
    with_rel!(
        "SELECT format('index %s valid=%s', pg_get_indexdef(i.indexrelid), i.indisvalid)
         FROM rel JOIN pg_index i ON i.indrelid = rel.oid"
    ),
    with_rel!(
        "SELECT format('constraint %I on %s %s', k.conname, name, pg_get_constraintdef(k.oid))
         FROM rel JOIN pg_constraint k ON k.conrelid = rel.oid"
    ),
    with_rel!(
        "SELECT format('trigger %s enabled=%s', pg_get_triggerdef(t.oid), t.tgenabled)
         FROM rel JOIN pg_trigger t ON t.tgrelid = rel.oid WHERE NOT t.tgisinternal"
    ),
    with_rel!(
        "SELECT format('policy %I on %s command=%s permissive=%s roles=%s using=%s check=%s',
             p.polname, name, p.polcmd, p.polpermissive, p.polroles::regrole[],
             pg_get_expr(p.polqual, p.polrelid), pg_get_expr(p.polwithcheck, p.polrelid))
         FROM rel JOIN pg_policy p ON p.polrelid = rel.oid"
    ),
    // Without explicit grants the ACL is NULL: `acldefault` makes it equal to
    // the ACL left behind by a GRANT followed by its REVOKE.
    with_rel!(
        "SELECT format('grant %s on %s to %s grantable=%s', g.privilege_type, name,
             g.grantee::regrole, g.is_grantable)
         FROM rel, aclexplode(coalesce(relacl, acldefault(
             CASE relkind WHEN 'S' THEN 's' ELSE 'r' END::\"char\", relowner))) g"
    ),
    with_rel!(
        "SELECT format('grant %s on %s.%I to %s grantable=%s', g.privilege_type, name, a.attname,
             g.grantee::regrole, g.is_grantable)
         FROM rel JOIN pg_attribute a ON a.attrelid = rel.oid, aclexplode(a.attacl) g
         WHERE NOT a.attisdropped"
    ),
    with_fun!(
        "SELECT format('function %s owner=%s %s', name, pg_get_userbyid(proowner),
             pg_get_functiondef(oid))
         FROM fun"
    ),
    with_fun!(
        "SELECT format('grant %s on function %s to %s grantable=%s', g.privilege_type, name,
             g.grantee::regrole, g.is_grantable)
         FROM fun, aclexplode(coalesce(proacl, acldefault('f', proowner))) g"
    ),
    // Enums and domains.
    "SELECT format('type %I.%I kind=%s base=%s notnull=%s default=%s labels=%s checks=%s',
         n.nspname, t.typname, t.typtype, format_type(t.typbasetype, t.typtypmod), t.typnotnull,
         t.typdefault,
         (SELECT array_agg(e.enumlabel ORDER BY e.enumsortorder) FROM pg_enum e
          WHERE e.enumtypid = t.oid),
         (SELECT array_agg(pg_get_constraintdef(k.oid) ORDER BY k.conname) FROM pg_constraint k
          WHERE k.contypid = t.oid))
     FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace
     WHERE t.typtype IN ('e', 'd')
       AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
       AND NOT EXISTS (SELECT FROM pg_depend d WHERE d.deptype = 'e'
           AND d.classid = 'pg_type'::regclass AND d.objid = t.oid)",
    "SELECT format('grant %s on schema %I to %s grantable=%s', g.privilege_type, n.nspname,
         g.grantee::regrole, g.is_grantable)
     FROM pg_namespace n, aclexplode(coalesce(n.nspacl, acldefault('n', n.nspowner))) g
     WHERE n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'",
    "SELECT format('default grant by %s in %s for %s: %s', defaclrole::regrole,
         defaclnamespace::regnamespace, defaclobjtype, defaclacl)
     FROM pg_default_acl",
];

pub(crate) async fn postgres(conn: &mut PgConnection) -> Snapshot {
    let mut snapshot = Snapshot::new();
    for query in POSTGRES_QUERIES {
        let lines: Vec<String> = sqlx::query_scalar(*query)
            .fetch_all(&mut *conn)
            .await
            .expect("catalog query");
        snapshot.extend(lines);
    }
    snapshot
}

// ---------------------------------------------------------------- SQLite

/// `sqlite_schema` stores the text of each `CREATE`, which holds everything
/// (checks included) but also comments, white space and quotes that a rebuilt
/// or altered table does not reproduce: those are normalized away.
pub(crate) async fn sqlite(conn: &mut SqliteConnection) -> Snapshot {
    let objects: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT type, name, sql FROM sqlite_schema \
         WHERE sql IS NOT NULL AND tbl_name <> '_sqlx_migrations' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(conn)
    .await
    .expect("schema query");
    let mut snapshot = Snapshot::new();
    for (kind, name, sql) in objects {
        let tokens = normalize(&sql);
        if kind == "table" {
            for definition in definitions(&tokens) {
                snapshot.insert(format!("table {name}: {definition}"));
            }
        } else {
            snapshot.insert(format!("{kind} {name}: {}", tokens.join(" ")));
        }
    }
    snapshot
}

/// Splits `sql` into words, punctuation and string literals, without
/// comments, white space or identifier quotes.
fn normalize(sql: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_alphanumeric() || c == '_' {
            word.push(c);
            continue;
        }
        if !word.is_empty() {
            tokens.push(std::mem::take(&mut word));
        }
        match c {
            '-' if chars.peek() == Some(&'-') => {
                chars.by_ref().find(|c| *c == '\n');
            }
            '\'' => {
                let literal: String = chars.by_ref().take_while(|c| *c != '\'').collect();
                tokens.push(format!("'{literal}'"));
            }
            '"' => {}
            c if c.is_whitespace() => {}
            c => tokens.push(c.to_string()),
        }
    }
    if !word.is_empty() {
        tokens.push(word);
    }
    tokens
}

/// The columns and constraints of a tokenized `CREATE TABLE`, plus what
/// surrounds the list (`CREATE TABLE name ... STRICT`).
fn definitions(tokens: &[String]) -> Vec<String> {
    let mut depth = 0_u32;
    let mut outside = Vec::new();
    let mut inside = vec![Vec::new()];
    for token in tokens {
        match token.as_str() {
            "(" => depth += 1,
            ")" => depth -= 1,
            "," if depth == 1 => {
                inside.push(Vec::new());
                continue;
            }
            _ => {}
        }
        let group = if depth == 0 {
            &mut outside
        } else {
            inside.last_mut().expect("never empty")
        };
        group.push(token.as_str());
    }
    inside.push(outside);
    inside.iter().map(|group| group.join(" ")).collect()
}
