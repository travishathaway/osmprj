use crate::error::OsmprjError;
use sqlx::postgres::{PgConnectOptions, PgConnection};
use sqlx::{ConnectOptions, Row};
use std::str::FromStr;

pub async fn connect(database_url: &str) -> Result<PgConnection, OsmprjError> {
    let opts = PgConnectOptions::from_str(database_url).map_err(|e| {
        OsmprjError::DatabaseConnectFailed {
            message: e.to_string(),
            url: database_url.to_string(),
        }
    })?;

    opts.connect()
        .await
        .map_err(|e| OsmprjError::DatabaseConnectFailed {
            message: e.to_string(),
            url: database_url.to_string(),
        })
}

pub async fn schema_exists(conn: &mut PgConnection, schema: &str) -> Result<bool, OsmprjError> {
    let row = sqlx::query("SELECT 1 FROM information_schema.schemata WHERE schema_name = $1")
        .bind(schema)
        .fetch_optional(conn)
        .await
        .map_err(|e| OsmprjError::DatabaseQueryFailed {
            message: e.to_string(),
        })?;
    Ok(row.is_some())
}

pub async fn source_is_updatable(
    conn: &mut PgConnection,
    schema: &str,
) -> Result<bool, OsmprjError> {
    let sql =
        format!("SELECT value FROM \"{schema}\".osm2pgsql_properties WHERE property = 'updatable'");
    let row = sqlx::query(&sql).fetch_optional(conn).await.map_err(|e| {
        OsmprjError::DatabaseQueryFailed {
            message: e.to_string(),
        }
    })?;
    Ok(row
        .map(|r| r.try_get::<String, _>(0).ok().as_deref() == Some("true"))
        .unwrap_or(false))
}

/// A problem found by [`health_check`], with an actionable fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbIssue {
    pub problem: String,
    pub fix: String,
}

/// Format issues as a bulleted list for display in an error message.
pub fn format_issues(issues: &[DbIssue]) -> String {
    issues
        .iter()
        .map(|i| format!("  ✗ {}\n    → {}", i.problem, i.fix))
        .collect::<Vec<_>>()
        .join("\n")
}

fn query_err(e: sqlx::Error) -> OsmprjError {
    OsmprjError::DatabaseQueryFailed {
        message: e.to_string(),
    }
}

/// Check that the database is ready for an osm2pgsql import.
/// Returns every problem found (not fail-fast) along with how to fix it.
/// Returns `(database_name, issues)`.
pub async fn health_check(conn: &mut PgConnection) -> Result<(String, Vec<DbIssue>), OsmprjError> {
    let mut issues = Vec::new();

    let row = sqlx::query("SELECT current_database()::text, current_user::text")
        .fetch_one(&mut *conn)
        .await
        .map_err(query_err)?;
    let database: String = row.try_get(0).map_err(query_err)?;
    let user: String = row.try_get(1).map_err(query_err)?;

    let postgis_enabled = sqlx::query("SELECT 1 FROM pg_extension WHERE extname = 'postgis'")
        .fetch_optional(&mut *conn)
        .await
        .map_err(query_err)?
        .is_some();

    if !postgis_enabled {
        let available = sqlx::query("SELECT 1 FROM pg_available_extensions WHERE name = 'postgis'")
            .fetch_optional(&mut *conn)
            .await
            .map_err(query_err)?
            .is_some();
        issues.push(if available {
            DbIssue {
                problem: format!("The PostGIS extension is not enabled in database '{database}'"),
                fix: format!(
                    "Connect to '{database}' and run: CREATE EXTENSION postgis;\n      \
                     (this may require a superuser)"
                ),
            }
        } else {
            DbIssue {
                problem: "PostGIS is not installed on the PostgreSQL server".to_string(),
                fix: "Install the PostGIS package matching your PostgreSQL version, \
                      then run: CREATE EXTENSION postgis;"
                    .to_string(),
            }
        });
    }

    let can_create: bool =
        sqlx::query("SELECT has_database_privilege(current_user, current_database(), 'CREATE')")
            .fetch_one(&mut *conn)
            .await
            .map_err(query_err)?
            .try_get(0)
            .map_err(query_err)?;
    if !can_create {
        issues.push(DbIssue {
            problem: format!("User '{user}' cannot create schemas in database '{database}'"),
            fix: format!(
                "Run as a superuser: GRANT CREATE ON DATABASE \"{database}\" TO \"{user}\";"
            ),
        });
    }

    Ok((database, issues))
}

pub async fn create_schema(conn: &mut PgConnection, schema: &str) -> Result<(), OsmprjError> {
    let sql = format!("CREATE SCHEMA IF NOT EXISTS \"{schema}\"");
    sqlx::query(&sql)
        .execute(conn)
        .await
        .map_err(|e| OsmprjError::DatabaseQueryFailed {
            message: e.to_string(),
        })?;
    Ok(())
}

pub async fn drop_schema(conn: &mut PgConnection, schema: &str) -> Result<(), OsmprjError> {
    let sql = format!("DROP SCHEMA IF EXISTS \"{schema}\" CASCADE");
    sqlx::query(&sql)
        .execute(conn)
        .await
        .map_err(|e| OsmprjError::DatabaseQueryFailed {
            message: e.to_string(),
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_issues_lists_problem_and_fix() {
        let issues = vec![DbIssue {
            problem: "PostGIS missing".into(),
            fix: "CREATE EXTENSION postgis;".into(),
        }];
        let out = format_issues(&issues);
        assert!(out.contains("✗ PostGIS missing"));
        assert!(out.contains("→ CREATE EXTENSION postgis;"));
    }
}
