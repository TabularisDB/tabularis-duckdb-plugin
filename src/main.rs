mod motherduck;

use base64::Engine;
use duckdb::{
    types::{TimeUnit, Value},
    Config, Connection,
};
use serde_json::{json, Value as JsonValue};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};

// DuckDB 2.0 writes new files at the latest storage version, which DuckDB 1.x
// cannot open. Pin the DuckDB 1.x default so files created here stay readable
// by older DuckDB releases. Existing files keep their own storage version.
const STORAGE_COMPATIBILITY_VERSION: &str = "v0.10.2";

fn open_connection(db_path: &str) -> Result<Connection, String> {
    let config = Config::default()
        .with(
            "storage_compatibility_version",
            STORAGE_COMPATIBILITY_VERSION,
        )
        .map_err(|e| e.to_string())?;
    Connection::open_with_flags(db_path, config).map_err(|e| e.to_string())
}

#[derive(Hash, Eq, PartialEq)]
enum ConnectionKey {
    Local(String),
    MotherDuck {
        id: String,
        catalog: String,
        token_hash: [u8; 32],
    },
}

fn get_or_create_connection<'a>(
    connections: &'a mut HashMap<ConnectionKey, Connection>,
    params: &JsonValue,
    test_connection: bool,
) -> Result<&'a mut Connection, String> {
    use sha2::{Digest, Sha256};
    use std::collections::hash_map::Entry;

    let path = params["database"].as_str().unwrap_or(":memory:");
    let cloud = params["host"]
        .as_str()
        .and_then(|host| host.strip_prefix("md:"));
    let token = params["password"].as_str().unwrap_or("");
    let key = if let Some(catalog) = cloud {
        ConnectionKey::MotherDuck {
            id: params["connection_id"].as_str().unwrap_or("").to_owned(),
            catalog: catalog.to_owned(),
            token_hash: Sha256::digest(token.as_bytes()).into(),
        }
    } else {
        if path.to_ascii_lowercase().starts_with("md:")
            || path.to_ascii_lowercase().starts_with("motherduck:")
        {
            return Err("Choose Add Connection → DuckDB → Connect to MotherDuck.".into());
        }
        ConnectionKey::Local(path.to_owned())
    };
    // A remote connection test must authenticate again even if the host has
    // already used this token. A cached session could outlive a revoked token.
    if cloud.is_some() && test_connection {
        connections.remove(&key);
    }
    match connections.entry(key) {
        Entry::Occupied(entry) => Ok(entry.into_mut()),
        Entry::Vacant(entry) => {
            let conn = match cloud {
                Some(catalog) => motherduck::open(catalog, token)?,
                None => open_connection(path)?,
            };
            Ok(entry.insert(conn))
        }
    }
}

fn main() {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut connections = HashMap::new();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                eprintln!("Error reading from stdin: {}", e);
                break;
            }
        };

        if line.trim().is_empty() {
            continue;
        }

        let req: JsonValue = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("Failed to parse request: {}", e);
                continue;
            }
        };

        let id = req["id"].clone();
        let method = match req["method"].as_str() {
            Some(m) => m.to_string(),
            None => {
                send_error(&mut stdout, id, -32600, "Method not specified");
                continue;
            }
        };

        let params = &req["params"];

        if method == "extension" {
            match motherduck::import(params) {
                Ok(result) => send_success(&mut stdout, id, result),
                Err(message) => send_error(&mut stdout, id, -32000, &message),
            }
            continue;
        }

        let schema = params
            .get("schema")
            .and_then(|s| s.as_str())
            .unwrap_or("main")
            .to_string();

        let conn = match get_or_create_connection(
            &mut connections,
            &params["params"],
            method == "test_connection",
        ) {
            Ok(c) => c,
            Err(e) => {
                send_error(
                    &mut stdout,
                    id,
                    -32000,
                    &format!("Failed to connect to DuckDB: {}", e),
                );
                continue;
            }
        };

        match method.as_str() {
            "test_connection" => match conn.execute_batch("SELECT 1") {
                Ok(_) => send_success(&mut stdout, id, json!(true)),
                Err(e) => send_error(
                    &mut stdout,
                    id,
                    -32000,
                    &format!("Connection test failed: {}", e),
                ),
            },
            "get_databases" => {
                send_success(&mut stdout, id, json!(["main"]));
            }
            "get_schemas" => {
                send_success(&mut stdout, id, json!(["main"]));
            }
            "get_tables" => match get_tables(conn, &schema) {
                Ok(v) => send_success(&mut stdout, id, v),
                Err(e) => send_error(&mut stdout, id, -32001, &e),
            },
            "get_columns" => {
                let table = params.get("table").and_then(|t| t.as_str()).unwrap_or("");
                match get_columns(conn, table, &schema) {
                    Ok(v) => send_success(&mut stdout, id, v),
                    Err(e) => send_error(&mut stdout, id, -32002, &e),
                }
            }
            "get_foreign_keys" => {
                let table = params.get("table").and_then(|t| t.as_str()).unwrap_or("");
                match get_foreign_keys(conn, table, &schema) {
                    Ok(v) => send_success(&mut stdout, id, v),
                    Err(e) => send_error(&mut stdout, id, -32003, &e),
                }
            }
            "get_indexes" => {
                let table = params.get("table").and_then(|t| t.as_str()).unwrap_or("");
                match get_indexes(conn, table, &schema) {
                    Ok(v) => send_success(&mut stdout, id, v),
                    Err(e) => send_error(&mut stdout, id, -32004, &e),
                }
            }
            "get_views" => match get_views(conn, &schema) {
                Ok(v) => send_success(&mut stdout, id, v),
                Err(e) => send_error(&mut stdout, id, -32005, &e),
            },
            "get_view_definition" => {
                let view_name = params
                    .get("view_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                match get_view_definition(conn, view_name, &schema) {
                    Ok(v) => send_success(&mut stdout, id, json!(v)),
                    Err(e) => send_error(&mut stdout, id, -32006, &e),
                }
            }
            "get_view_columns" => {
                let view_name = params
                    .get("view_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                match get_columns(conn, view_name, &schema) {
                    Ok(v) => send_success(&mut stdout, id, v),
                    Err(e) => send_error(&mut stdout, id, -32007, &e),
                }
            }
            "create_view" => {
                let view_name = params
                    .get("view_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let definition = params
                    .get("definition")
                    .and_then(|d| d.as_str())
                    .unwrap_or("");
                match create_view(conn, view_name, definition) {
                    Ok(()) => send_success(&mut stdout, id, json!(null)),
                    Err(e) => send_error(&mut stdout, id, -32008, &e),
                }
            }
            "alter_view" => {
                let view_name = params
                    .get("view_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let definition = params
                    .get("definition")
                    .and_then(|d| d.as_str())
                    .unwrap_or("");
                match alter_view(conn, view_name, definition) {
                    Ok(()) => send_success(&mut stdout, id, json!(null)),
                    Err(e) => send_error(&mut stdout, id, -32009, &e),
                }
            }
            "drop_view" => {
                let view_name = params
                    .get("view_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                match drop_view(conn, view_name) {
                    Ok(()) => send_success(&mut stdout, id, json!(null)),
                    Err(e) => send_error(&mut stdout, id, -32010, &e),
                }
            }
            "open_data_file" => {
                let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let format = params.get("format").and_then(|v| v.as_str()).unwrap_or("");
                let table = params.get("table").and_then(|v| v.as_str()).unwrap_or("");
                match open_data_file(conn, table, path, format) {
                    Ok(()) => send_success(&mut stdout, id, json!(null)),
                    Err(e) => send_error(&mut stdout, id, -32026, &e),
                }
            }
            "get_routines" | "get_routine_parameters" => {
                send_success(&mut stdout, id, json!([]));
            }
            "get_routine_definition" => {
                send_error(
                    &mut stdout,
                    id,
                    -32011,
                    "DuckDB does not support stored procedures",
                );
            }
            "execute_query" => {
                let query = params.get("query").and_then(|q| q.as_str()).unwrap_or("");
                let limit = params
                    .get("limit")
                    .and_then(|l| l.as_u64())
                    .map(|l| l as u32);
                let page = params
                    .get("page")
                    .and_then(|p| p.as_u64())
                    .map(|p| p as u32)
                    .unwrap_or(1);
                match execute_query(conn, query, limit, page) {
                    Ok(v) => send_success(&mut stdout, id, v),
                    Err(e) => send_error(&mut stdout, id, -32012, &e),
                }
            }
            "insert_record" => {
                let table = params.get("table").and_then(|t| t.as_str()).unwrap_or("");
                let data = params
                    .get("data")
                    .and_then(|d| d.as_object())
                    .cloned()
                    .unwrap_or_default();
                let max_blob_size = params
                    .get("max_blob_size")
                    .and_then(|m| m.as_u64())
                    .unwrap_or(100 * 1024 * 1024);
                match insert_record(conn, table, data, max_blob_size) {
                    Ok(n) => send_success(&mut stdout, id, json!(n)),
                    Err(e) => send_error(&mut stdout, id, -32013, &e),
                }
            }
            "update_record" => {
                let table = params.get("table").and_then(|t| t.as_str()).unwrap_or("");
                let pk_col = params.get("pk_col").and_then(|p| p.as_str()).unwrap_or("");
                let pk_val = params.get("pk_val").cloned().unwrap_or(JsonValue::Null);
                let col_name = params
                    .get("col_name")
                    .and_then(|c| c.as_str())
                    .unwrap_or("");
                let new_val = params.get("new_val").cloned().unwrap_or(JsonValue::Null);
                let max_blob_size = params
                    .get("max_blob_size")
                    .and_then(|m| m.as_u64())
                    .unwrap_or(100 * 1024 * 1024);
                match update_record(
                    conn,
                    table,
                    pk_col,
                    &pk_val,
                    col_name,
                    &new_val,
                    max_blob_size,
                ) {
                    Ok(n) => send_success(&mut stdout, id, json!(n)),
                    Err(e) => send_error(&mut stdout, id, -32014, &e),
                }
            }
            "delete_record" => {
                let table = params.get("table").and_then(|t| t.as_str()).unwrap_or("");
                let pk_col = params.get("pk_col").and_then(|p| p.as_str()).unwrap_or("");
                let pk_val = params.get("pk_val").cloned().unwrap_or(JsonValue::Null);
                match delete_record(conn, table, pk_col, &pk_val) {
                    Ok(n) => send_success(&mut stdout, id, json!(n)),
                    Err(e) => send_error(&mut stdout, id, -32015, &e),
                }
            }
            "get_schema_snapshot" => match get_schema_snapshot(conn, &schema) {
                Ok(v) => send_success(&mut stdout, id, v),
                Err(e) => send_error(&mut stdout, id, -32016, &e),
            },
            "get_all_columns_batch" => match get_all_columns_batch(conn, &schema) {
                Ok(v) => send_success(&mut stdout, id, v),
                Err(e) => send_error(&mut stdout, id, -32017, &e),
            },
            "get_all_foreign_keys_batch" => match get_all_foreign_keys_batch(conn, &schema) {
                Ok(v) => send_success(&mut stdout, id, v),
                Err(e) => send_error(&mut stdout, id, -32018, &e),
            },
            "get_create_table_sql" => {
                let table_name = params
                    .get("table_name")
                    .and_then(|t| t.as_str())
                    .unwrap_or("");
                let columns: Vec<JsonValue> = params
                    .get("columns")
                    .and_then(|c| c.as_array())
                    .cloned()
                    .unwrap_or_default();
                match ddl_get_create_table_sql(table_name, &columns) {
                    Ok(v) => send_success(&mut stdout, id, json!(v)),
                    Err(e) => send_error(&mut stdout, id, -32019, &e),
                }
            }
            "get_add_column_sql" => {
                let table = params.get("table").and_then(|t| t.as_str()).unwrap_or("");
                let column = params.get("column").cloned().unwrap_or(json!({}));
                match ddl_get_add_column_sql(table, &column) {
                    Ok(v) => send_success(&mut stdout, id, json!(v)),
                    Err(e) => send_error(&mut stdout, id, -32020, &e),
                }
            }
            "get_alter_column_sql" => {
                let table = params.get("table").and_then(|t| t.as_str()).unwrap_or("");
                let old_column = params.get("old_column").cloned().unwrap_or(json!({}));
                let new_column = params.get("new_column").cloned().unwrap_or(json!({}));
                match ddl_get_alter_column_sql(table, &old_column, &new_column) {
                    Ok(v) => send_success(&mut stdout, id, json!(v)),
                    Err(e) => send_error(&mut stdout, id, -32021, &e),
                }
            }
            "get_create_index_sql" => {
                let table = params.get("table").and_then(|t| t.as_str()).unwrap_or("");
                let index_name = params
                    .get("index_name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("");
                let columns: Vec<String> = params
                    .get("columns")
                    .and_then(|c| c.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                let is_unique = params
                    .get("is_unique")
                    .and_then(|u| u.as_bool())
                    .unwrap_or(false);
                match ddl_get_create_index_sql(table, index_name, &columns, is_unique) {
                    Ok(v) => send_success(&mut stdout, id, json!(v)),
                    Err(e) => send_error(&mut stdout, id, -32022, &e),
                }
            }
            "get_create_foreign_key_sql" => {
                let table = params.get("table").and_then(|t| t.as_str()).unwrap_or("");
                let fk_name = params.get("fk_name").and_then(|n| n.as_str()).unwrap_or("");
                let column = params.get("column").and_then(|c| c.as_str()).unwrap_or("");
                let ref_table = params
                    .get("ref_table")
                    .and_then(|t| t.as_str())
                    .unwrap_or("");
                let ref_column = params
                    .get("ref_column")
                    .and_then(|c| c.as_str())
                    .unwrap_or("");
                let on_delete = params.get("on_delete").and_then(|d| d.as_str());
                let on_update = params.get("on_update").and_then(|u| u.as_str());
                match ddl_get_create_foreign_key_sql(
                    table, fk_name, column, ref_table, ref_column, on_delete, on_update,
                ) {
                    Ok(v) => send_success(&mut stdout, id, json!(v)),
                    Err(e) => send_error(&mut stdout, id, -32023, &e),
                }
            }
            "drop_index" => {
                let index_name = params
                    .get("index_name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("");
                let sql = format!("DROP INDEX {}", escape_identifier(index_name));
                match conn.execute_batch(&sql) {
                    Ok(_) => send_success(&mut stdout, id, json!(null)),
                    Err(e) => send_error(&mut stdout, id, -32024, &e.to_string()),
                }
            }
            "drop_foreign_key" => {
                let table = params.get("table").and_then(|t| t.as_str()).unwrap_or("");
                let fk_name = params.get("fk_name").and_then(|n| n.as_str()).unwrap_or("");
                let sql = format!(
                    "ALTER TABLE {} DROP CONSTRAINT {}",
                    escape_identifier(table),
                    escape_identifier(fk_name)
                );
                match conn.execute_batch(&sql) {
                    Ok(_) => send_success(&mut stdout, id, json!(null)),
                    Err(e) => send_error(&mut stdout, id, -32025, &e.to_string()),
                }
            }
            _ => {
                send_error(
                    &mut stdout,
                    id,
                    -32601,
                    &format!("Method '{}' not implemented", method),
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// JSON-RPC helpers
// ---------------------------------------------------------------------------

fn send_success(stdout: &mut io::Stdout, id: JsonValue, result: JsonValue) {
    let response = json!({
        "jsonrpc": "2.0",
        "result": result,
        "id": id
    });
    let mut res_str = serde_json::to_string(&response).unwrap();
    res_str.push('\n');
    stdout.write_all(res_str.as_bytes()).unwrap();
    stdout.flush().unwrap();
}

fn send_error(stdout: &mut io::Stdout, id: JsonValue, code: i32, message: &str) {
    let response = json!({
        "jsonrpc": "2.0",
        "error": {
            "code": code,
            "message": message
        },
        "id": id
    });
    let mut res_str = serde_json::to_string(&response).unwrap();
    res_str.push('\n');
    stdout.write_all(res_str.as_bytes()).unwrap();
    stdout.flush().unwrap();
}

// ---------------------------------------------------------------------------
// SQL utilities
// ---------------------------------------------------------------------------

fn escape_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn escape_string_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

// ---------------------------------------------------------------------------
// Data files
// ---------------------------------------------------------------------------

/// Formats advertised by `capabilities.data_files` in the manifest. Keep the
/// two lists in sync: Tabularis only offers a format the manifest declares.
const DATA_FILE_FORMATS: &[&str] = &["csv", "tsv", "json", "ndjson", "parquet"];

/// Table function call that scans `path` as `format`.
fn data_file_relation(path: &str, format: &str) -> Result<String, String> {
    let file = escape_string_literal(path);
    match format {
        "csv" => Ok(format!("read_csv({file}, auto_detect = true)")),
        "tsv" => Ok(format!(
            "read_csv({file}, delim = '\\t', auto_detect = true)"
        )),
        "json" => Ok(format!("read_json_auto({file})")),
        "ndjson" => Ok(format!(
            "read_json_auto({file}, format = 'newline_delimited')"
        )),
        "parquet" => Ok(format!("read_parquet({file})")),
        other => Err(format!(
            "Unsupported data file format '{}' (supported: {})",
            other,
            DATA_FILE_FORMATS.join(", ")
        )),
    }
}

/// Exposes a data file as a view named `table`.
///
/// The view scans the file on every query, so nothing is copied into the
/// database and no handle stays open between queries. Opening the same name
/// again replaces the previous view.
fn open_data_file(conn: &Connection, table: &str, path: &str, format: &str) -> Result<(), String> {
    if table.is_empty() {
        return Err("Data file table name is required".to_string());
    }
    if path.is_empty() {
        return Err("Data file path is required".to_string());
    }
    let relation = data_file_relation(path, format)?;
    let sql = format!(
        "CREATE OR REPLACE VIEW {} AS SELECT * FROM {}",
        escape_identifier(table),
        relation
    );
    conn.execute_batch(&sql)
        .map_err(|e| format!("Failed to open data file: {}", e))
}

// ---------------------------------------------------------------------------
// DDL generation helpers
// ---------------------------------------------------------------------------

fn col_name(col: &JsonValue) -> &str {
    col.get("name").and_then(|v| v.as_str()).unwrap_or("")
}
fn col_type(col: &JsonValue) -> &str {
    col.get("data_type")
        .and_then(|v| v.as_str())
        .unwrap_or("TEXT")
}
fn col_nullable(col: &JsonValue) -> bool {
    col.get("is_nullable")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}
fn col_pk(col: &JsonValue) -> bool {
    col.get("is_pk").and_then(|v| v.as_bool()).unwrap_or(false)
}
fn col_default(col: &JsonValue) -> Option<&str> {
    col.get("default_value").and_then(|v| v.as_str())
}

fn ddl_get_create_table_sql(
    table_name: &str,
    columns: &[JsonValue],
) -> Result<Vec<String>, String> {
    let mut col_defs = Vec::new();
    let mut pk_cols = Vec::new();
    for col in columns {
        let mut def = format!("{} {}", escape_identifier(col_name(col)), col_type(col));
        if !col_nullable(col) {
            def.push_str(" NOT NULL");
        }
        if let Some(default) = col_default(col) {
            def.push_str(&format!(" DEFAULT {}", default));
        }
        col_defs.push(def);
        if col_pk(col) {
            pk_cols.push(escape_identifier(col_name(col)));
        }
    }
    if !pk_cols.is_empty() {
        col_defs.push(format!("PRIMARY KEY ({})", pk_cols.join(", ")));
    }
    Ok(vec![format!(
        "CREATE TABLE {} (\n  {}\n)",
        escape_identifier(table_name),
        col_defs.join(",\n  ")
    )])
}

fn ddl_get_add_column_sql(table: &str, column: &JsonValue) -> Result<Vec<String>, String> {
    let mut def = format!(
        "ALTER TABLE {} ADD COLUMN {} {}",
        escape_identifier(table),
        escape_identifier(col_name(column)),
        col_type(column)
    );
    if !col_nullable(column) {
        def.push_str(" NOT NULL");
    }
    if let Some(default) = col_default(column) {
        def.push_str(&format!(" DEFAULT {}", default));
    }
    Ok(vec![def])
}

fn ddl_get_alter_column_sql(
    table: &str,
    old_col: &JsonValue,
    new_col: &JsonValue,
) -> Result<Vec<String>, String> {
    let tbl = escape_identifier(table);
    let old_name = col_name(old_col);
    let new_name = col_name(new_col);
    let mut stmts = Vec::new();

    if old_name != new_name {
        stmts.push(format!(
            "ALTER TABLE {} RENAME COLUMN {} TO {}",
            tbl,
            escape_identifier(old_name),
            escape_identifier(new_name)
        ));
    }

    let col_ref = escape_identifier(new_name);

    if col_type(old_col) != col_type(new_col) {
        stmts.push(format!(
            "ALTER TABLE {} ALTER COLUMN {} TYPE {}",
            tbl,
            col_ref,
            col_type(new_col)
        ));
    }

    if col_nullable(old_col) != col_nullable(new_col) {
        if col_nullable(new_col) {
            stmts.push(format!(
                "ALTER TABLE {} ALTER COLUMN {} DROP NOT NULL",
                tbl, col_ref
            ));
        } else {
            stmts.push(format!(
                "ALTER TABLE {} ALTER COLUMN {} SET NOT NULL",
                tbl, col_ref
            ));
        }
    }

    if col_default(old_col) != col_default(new_col) {
        if let Some(default) = col_default(new_col) {
            stmts.push(format!(
                "ALTER TABLE {} ALTER COLUMN {} SET DEFAULT {}",
                tbl, col_ref, default
            ));
        } else {
            stmts.push(format!(
                "ALTER TABLE {} ALTER COLUMN {} DROP DEFAULT",
                tbl, col_ref
            ));
        }
    }

    if stmts.is_empty() {
        return Err("No changes detected".into());
    }
    Ok(stmts)
}

fn ddl_get_create_index_sql(
    table: &str,
    index_name: &str,
    columns: &[String],
    is_unique: bool,
) -> Result<Vec<String>, String> {
    let unique = if is_unique { "UNIQUE " } else { "" };
    let cols: Vec<String> = columns.iter().map(|c| escape_identifier(c)).collect();
    Ok(vec![format!(
        "CREATE {}INDEX {} ON {} ({})",
        unique,
        escape_identifier(index_name),
        escape_identifier(table),
        cols.join(", ")
    )])
}

fn ddl_get_create_foreign_key_sql(
    table: &str,
    fk_name: &str,
    column: &str,
    ref_table: &str,
    ref_column: &str,
    on_delete: Option<&str>,
    on_update: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut sql = format!(
        "ALTER TABLE {} ADD CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({})",
        escape_identifier(table),
        escape_identifier(fk_name),
        escape_identifier(column),
        escape_identifier(ref_table),
        escape_identifier(ref_column)
    );
    if let Some(action) = on_delete {
        sql.push_str(&format!(" ON DELETE {}", action));
    }
    if let Some(action) = on_update {
        sql.push_str(&format!(" ON UPDATE {}", action));
    }
    Ok(vec![sql])
}

/// Formats a JSON value as a SQL literal suitable for inline use in DuckDB queries.
/// Uses `__USE_DEFAULT__` sentinel to emit `DEFAULT`, decodes blob wire format to hex.
fn sql_format_value(v: &JsonValue, max_blob_size: u64) -> Result<String, String> {
    match v {
        JsonValue::Null => Ok("NULL".to_string()),
        JsonValue::Bool(b) => Ok(if *b { "TRUE" } else { "FALSE" }.to_string()),
        JsonValue::Number(n) => Ok(n.to_string()),
        JsonValue::String(s) => {
            if s == "__USE_DEFAULT__" {
                return Ok("DEFAULT".to_string());
            }
            if let Some(bytes) = decode_blob_wire_format(s, max_blob_size) {
                let hex: String = bytes.iter().map(|b| format!("{:02x}", b)).collect();
                return Ok(format!("decode('{}', 'hex')", hex));
            }
            let escaped = s.replace('\'', "''");
            Ok(format!("'{}'", escaped))
        }
        _ => Err(format!("Unsupported value type for SQL parameter: {:?}", v)),
    }
}

/// Decodes the Tabularis blob wire format ("BLOB:…" or "BLOB_FILE_REF:…") to raw bytes.
fn decode_blob_wire_format(value: &str, max_size: u64) -> Option<Vec<u8>> {
    if value.starts_with("BLOB_FILE_REF:") {
        let rest = value.strip_prefix("BLOB_FILE_REF:")?;
        let parts: Vec<&str> = rest.splitn(3, ':').collect();
        if parts.len() != 3 {
            return None;
        }
        let file_size: u64 = parts[0].parse().ok()?;
        if file_size > max_size {
            return None;
        }
        return std::fs::read(parts[2]).ok();
    }

    // Format: "BLOB:<total_size>:<mime_type>:<base64_data>"
    let rest = value.strip_prefix("BLOB:")?;
    let after_size = rest.split_once(':')?.1;
    let base64_data = after_size.split_once(':')?.1;
    base64::engine::general_purpose::STANDARD
        .decode(base64_data)
        .ok()
}

// ---------------------------------------------------------------------------
// Schema inspection
// ---------------------------------------------------------------------------

fn get_tables(conn: &Connection, schema: &str) -> Result<JsonValue, String> {
    let mut stmt = conn
        .prepare(
            "SELECT t.table_name, dt.comment \
             FROM information_schema.tables t \
             LEFT JOIN duckdb_tables() dt \
               ON dt.database_name = t.table_catalog \
              AND dt.schema_name = t.table_schema \
              AND dt.table_name = t.table_name \
             WHERE t.table_catalog = current_database() AND t.table_schema = ? AND t.table_type = 'BASE TABLE' \
             ORDER BY t.table_name",
        )
        .map_err(|e| e.to_string())?;

    let iter = stmt
        .query_map([schema], |row| {
            Ok(json!({
                "name": row.get::<_, String>(0)?,
                "comment": row.get::<_, Option<String>>(1)?,
            }))
        })
        .map_err(|e| e.to_string())?;

    let mut tables = Vec::new();
    for t in iter {
        tables.push(t.map_err(|e| e.to_string())?);
    }
    Ok(json!(tables))
}

/// Returns the set of primary-key column names for a table.
///
/// Queries `duckdb_constraints()` which is the native DuckDB approach for
/// discovering primary key columns.
fn get_primary_keys(
    conn: &Connection,
    table_name: &str,
    schema: &str,
) -> std::collections::HashSet<String> {
    let mut set = std::collections::HashSet::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT unnest(constraint_column_names) AS pk_col \
         FROM duckdb_constraints() \
         WHERE database_name = current_database() AND table_name = ? AND constraint_type = 'PRIMARY KEY' AND schema_name = ?",
    ) else {
        return set;
    };
    let Ok(iter) = stmt.query_map([table_name, schema], |row| row.get::<_, String>(0)) else {
        return set;
    };
    for col in iter.flatten() {
        set.insert(col);
    }
    set
}

/// Returns a map of table_name → set of PK column names for all tables in the schema.
fn get_all_primary_keys(
    conn: &Connection,
    schema: &str,
) -> HashMap<String, std::collections::HashSet<String>> {
    let mut result: HashMap<String, std::collections::HashSet<String>> = HashMap::new();

    // First, get all table names in the schema
    let Ok(mut table_stmt) = conn.prepare(
        "SELECT table_name FROM information_schema.tables \
         WHERE table_catalog = current_database() AND table_schema = ? AND table_type = 'BASE TABLE'",
    ) else {
        return result;
    };
    let Ok(table_iter) = table_stmt.query_map([schema], |row| row.get::<_, String>(0)) else {
        return result;
    };

    let table_names: Vec<String> = table_iter.flatten().collect();
    for table_name in table_names {
        let pks = get_primary_keys(conn, &table_name, schema);
        if !pks.is_empty() {
            result.insert(table_name, pks);
        }
    }
    result
}

fn get_columns(conn: &Connection, table_name: &str, schema: &str) -> Result<JsonValue, String> {
    let pk_cols = get_primary_keys(conn, table_name, schema);

    let mut stmt = conn
        .prepare(
            "SELECT c.column_name, c.data_type, c.is_nullable, c.column_default, dc.comment \
             FROM information_schema.columns c \
             LEFT JOIN duckdb_columns() dc \
               ON dc.database_name = c.table_catalog \
              AND dc.schema_name = c.table_schema \
              AND dc.table_name = c.table_name \
              AND dc.column_name = c.column_name \
             WHERE c.table_catalog = current_database() AND c.table_name = ? AND c.table_schema = ? \
             ORDER BY c.ordinal_position",
        )
        .map_err(|e| e.to_string())?;

    let col_iter = stmt
        .query_map([table_name, schema], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;

    let mut columns = Vec::new();

    for c in col_iter {
        let (col_name, data_type, is_nullable, default_value, comment) =
            c.map_err(|e| e.to_string())?;
        let is_pk = pk_cols.contains(&col_name);
        let is_auto_increment = data_type.to_uppercase().contains("SERIAL")
            || default_value
                .as_deref()
                .map(|d| d.to_lowercase().contains("nextval"))
                .unwrap_or(false);

        columns.push(json!({
            "name": col_name,
            "data_type": data_type,
            "is_pk": is_pk,
            "is_nullable": is_nullable == "YES",
            "is_auto_increment": is_auto_increment,
            "default_value": default_value,
            "comment": comment,
        }));
    }

    Ok(json!(columns))
}

fn get_foreign_keys(
    conn: &Connection,
    table_name: &str,
    schema: &str,
) -> Result<JsonValue, String> {
    let mut stmt = conn
        .prepare(
            "SELECT \
                unnest(constraint_column_names) as column_name, \
                referenced_table as ref_table, \
                unnest(referenced_column_names) as ref_column, \
                constraint_name as name \
             FROM duckdb_constraints() \
             WHERE database_name = current_database() AND table_name = ? AND constraint_type = 'FOREIGN KEY' AND schema_name = ?",
        )
        .map_err(|e| e.to_string())?;

    let iter = stmt
        .query_map([table_name, schema], |row| {
            Ok(json!({
                "name": row.get::<_, String>(3)?,
                "column_name": row.get::<_, String>(0)?,
                "ref_table": row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                "ref_column": row.get::<_, String>(2)?,
                "on_delete": null,
                "on_update": null,
            }))
        })
        .map_err(|e| e.to_string())?;

    let mut fks = Vec::new();
    for fk in iter {
        match fk {
            Ok(v) => fks.push(v),
            Err(_) => continue,
        }
    }
    Ok(json!(fks))
}

fn get_indexes(conn: &Connection, table_name: &str, schema: &str) -> Result<JsonValue, String> {
    let mut stmt = match conn.prepare(
        "SELECT index_name, unnest(expressions) as col_expr, is_unique, is_primary \
         FROM duckdb_indexes() \
         WHERE database_name = current_database() AND table_name = ? AND schema_name = ?",
    ) {
        Ok(s) => s,
        Err(_) => return Ok(json!([])),
    };

    let iter = match stmt.query_map([table_name, schema], |row| {
        Ok(json!({
            "name": row.get::<_, String>(0)?,
            "column_name": row.get::<_, String>(1)?,
            "is_unique": row.get::<_, bool>(2).unwrap_or(false),
            "is_primary": row.get::<_, bool>(3).unwrap_or(false),
            "seq_in_index": 0,
        }))
    }) {
        Ok(i) => i,
        Err(_) => return Ok(json!([])),
    };

    let mut indexes = Vec::new();
    for idx in iter {
        match idx {
            Ok(v) => indexes.push(v),
            Err(_) => continue,
        }
    }
    Ok(json!(indexes))
}

// ---------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------

fn get_views(conn: &Connection, schema: &str) -> Result<JsonValue, String> {
    let mut stmt = conn
        .prepare(
            "SELECT view_name \
             FROM duckdb_views() \
             WHERE schema_name = ? \
               AND database_name = current_database() \
               AND NOT internal \
             ORDER BY view_name",
        )
        .map_err(|e| e.to_string())?;

    let iter = stmt
        .query_map([schema], |row| {
            Ok(json!({
                "name": row.get::<_, String>(0)?,
                "definition": null,
            }))
        })
        .map_err(|e| e.to_string())?;

    let mut views = Vec::new();
    for v in iter {
        views.push(v.map_err(|e| e.to_string())?);
    }
    Ok(json!(views))
}

fn get_view_definition(conn: &Connection, view_name: &str, schema: &str) -> Result<String, String> {
    let mut stmt = conn
        .prepare(
            "SELECT view_definition \
             FROM information_schema.views \
             WHERE table_catalog = current_database() AND table_name = ? AND table_schema = ?",
        )
        .map_err(|e| e.to_string())?;

    stmt.query_row([view_name, schema], |row| row.get::<_, String>(0))
        .map_err(|e| format!("Failed to get view definition: {}", e))
}

fn create_view(conn: &Connection, view_name: &str, definition: &str) -> Result<(), String> {
    let sql = format!(
        "CREATE VIEW {} AS {}",
        escape_identifier(view_name),
        definition
    );
    conn.execute_batch(&sql)
        .map_err(|e| format!("Failed to create view: {}", e))
}

fn alter_view(conn: &Connection, view_name: &str, definition: &str) -> Result<(), String> {
    let drop_sql = format!("DROP VIEW IF EXISTS {}", escape_identifier(view_name));
    conn.execute_batch(&drop_sql)
        .map_err(|e| format!("Failed to drop view: {}", e))?;

    let create_sql = format!(
        "CREATE VIEW {} AS {}",
        escape_identifier(view_name),
        definition
    );
    conn.execute_batch(&create_sql)
        .map_err(|e| format!("Failed to recreate view: {}", e))
}

fn drop_view(conn: &Connection, view_name: &str) -> Result<(), String> {
    let sql = format!("DROP VIEW IF EXISTS {}", escape_identifier(view_name));
    conn.execute_batch(&sql)
        .map_err(|e| format!("Failed to drop view: {}", e))
}

// ---------------------------------------------------------------------------
// Query execution
// ---------------------------------------------------------------------------

fn execute_query(
    conn: &Connection,
    query: &str,
    limit: Option<u32>,
    page: u32,
) -> Result<JsonValue, String> {
    let upper = query.trim_start().to_uppercase();
    let is_select = upper.starts_with("SELECT")
        || upper.starts_with("WITH")
        || upper.starts_with("SHOW")
        || upper.starts_with("DESCRIBE")
        || upper.starts_with("EXPLAIN")
        || upper.starts_with("FROM");

    if !is_select {
        let mut stmt = conn.prepare(query).map_err(|e| e.to_string())?;
        let affected = stmt.execute([]).map_err(|e| e.to_string())?;
        return Ok(json!({
            "columns": [],
            "rows": [],
            "affected_rows": affected,
            "truncated": false,
            "has_more": false,
            "pagination": null,
        }));
    }

    // SELECT with pagination — LIMIT +1 trick (no COUNT query)
    if let Some(l) = limit {
        let page = if page == 0 { 1 } else { page };
        let offset = u64::from(page - 1) * u64::from(l);
        let fetch = u64::from(l) + 1;
        // Keep ORDER BY in its original scope: it may reference a table alias,
        // an unprojected column, or a window expression inside a nested SELECT.
        let inner = query.trim_end().trim_end_matches(';');
        let paginated_query =
            format!("SELECT * FROM (\n{inner}\n) AS __page_subq__ LIMIT {fetch} OFFSET {offset}");

        let (columns, mut rows_data) = run_select(conn, &paginated_query)?;
        let has_more = rows_data.len() > l as usize;
        if has_more {
            rows_data.truncate(l as usize);
        }

        return Ok(json!({
            "columns": columns,
            "rows": rows_data,
            "affected_rows": 0,
            "truncated": has_more,
            "has_more": has_more,
            "pagination": {
                "page": page,
                "page_size": l,
                "total_rows": null,
                "has_more": has_more,
            },
        }));
    }

    // SELECT without pagination
    let (columns, rows_data) = run_select(conn, query)?;
    Ok(json!({
        "columns": columns,
        "rows": rows_data,
        "affected_rows": 0,
        "truncated": false,
        "has_more": false,
        "pagination": null,
    }))
}

/// Runs a SELECT query and returns (column_names, rows).
fn run_select(conn: &Connection, query: &str) -> Result<(Vec<String>, Vec<JsonValue>), String> {
    let mut stmt = conn.prepare(query).map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;

    let col_count = rows.as_ref().map(|s| s.column_count()).unwrap_or(0);
    let column_names: Vec<String> = rows
        .as_ref()
        .map(|s| s.column_names().into_iter().collect())
        .unwrap_or_default();

    let mut rows_data: Vec<JsonValue> = Vec::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let mut row_vec = Vec::new();
        for i in 0..col_count {
            let val_ref = row.get_ref(i).map_err(|e| e.to_string())?;
            let val = Value::from(val_ref);
            row_vec.push(duckdb_value_to_json(val));
        }
        rows_data.push(JsonValue::Array(row_vec));
    }

    Ok((column_names, rows_data))
}

// ---------------------------------------------------------------------------
// CRUD
// ---------------------------------------------------------------------------

fn insert_record(
    conn: &Connection,
    table: &str,
    data: serde_json::Map<String, JsonValue>,
    max_blob_size: u64,
) -> Result<u64, String> {
    if data.is_empty() {
        let sql = format!("INSERT INTO {} DEFAULT VALUES", escape_identifier(table));
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let affected = stmt.execute([]).map_err(|e| e.to_string())?;
        return Ok(affected as u64);
    }

    let cols: Vec<String> = data.keys().map(|k| escape_identifier(k)).collect();
    let mut vals = Vec::new();
    for v in data.values() {
        vals.push(sql_format_value(v, max_blob_size)?);
    }

    let sql = format!(
        "INSERT INTO {} ({}) VALUES ({})",
        escape_identifier(table),
        cols.join(", "),
        vals.join(", ")
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let affected = stmt.execute([]).map_err(|e| e.to_string())?;
    Ok(affected as u64)
}

fn update_record(
    conn: &Connection,
    table: &str,
    pk_col: &str,
    pk_val: &JsonValue,
    col_name: &str,
    new_val: &JsonValue,
    max_blob_size: u64,
) -> Result<u64, String> {
    let val_sql = sql_format_value(new_val, max_blob_size)?;
    let pk_sql = sql_format_value(pk_val, 0)?;

    let sql = format!(
        "UPDATE {} SET {} = {} WHERE {} = {}",
        escape_identifier(table),
        escape_identifier(col_name),
        val_sql,
        escape_identifier(pk_col),
        pk_sql
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let affected = stmt.execute([]).map_err(|e| e.to_string())?;
    Ok(affected as u64)
}

fn delete_record(
    conn: &Connection,
    table: &str,
    pk_col: &str,
    pk_val: &JsonValue,
) -> Result<u64, String> {
    let pk_sql = sql_format_value(pk_val, 0)?;

    let sql = format!(
        "DELETE FROM {} WHERE {} = {}",
        escape_identifier(table),
        escape_identifier(pk_col),
        pk_sql
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let affected = stmt.execute([]).map_err(|e| e.to_string())?;
    Ok(affected as u64)
}

// ---------------------------------------------------------------------------
// Batch / snapshot
// ---------------------------------------------------------------------------

fn get_all_columns_batch(conn: &Connection, schema: &str) -> Result<JsonValue, String> {
    let pks_by_table = get_all_primary_keys(conn, schema);

    let mut stmt = conn
        .prepare(
            "SELECT c.table_name, c.column_name, c.data_type, c.is_nullable, \
                    c.column_default, dc.comment \
             FROM information_schema.columns c \
             LEFT JOIN duckdb_columns() dc \
               ON dc.database_name = c.table_catalog \
              AND dc.schema_name = c.table_schema \
              AND dc.table_name = c.table_name \
              AND dc.column_name = c.column_name \
             WHERE c.table_catalog = current_database() AND c.table_schema = ? \
             ORDER BY c.table_name, c.ordinal_position",
        )
        .map_err(|e| e.to_string())?;

    let iter = stmt
        .query_map([schema], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })
        .map_err(|e| e.to_string())?;

    let mut result: HashMap<String, Vec<JsonValue>> = HashMap::new();
    for row in iter {
        let (table_name, col_name, data_type, is_nullable, default_value, comment) =
            row.map_err(|e| e.to_string())?;
        let pk_cols = pks_by_table.get(&table_name).cloned().unwrap_or_default();
        let is_pk = pk_cols.contains(&col_name);
        let is_auto_increment = data_type.to_uppercase().contains("SERIAL")
            || default_value
                .as_deref()
                .map(|d| d.to_lowercase().contains("nextval"))
                .unwrap_or(false);

        result.entry(table_name).or_default().push(json!({
            "name": col_name,
            "data_type": data_type,
            "is_pk": is_pk,
            "is_nullable": is_nullable == "YES",
            "is_auto_increment": is_auto_increment,
            "default_value": default_value,
            "comment": comment,
        }));
    }
    Ok(json!(result))
}

fn get_all_foreign_keys_batch(conn: &Connection, schema: &str) -> Result<JsonValue, String> {
    let mut stmt = conn
        .prepare(
            "SELECT \
                table_name, \
                unnest(constraint_column_names) as column_name, \
                referenced_table as ref_table, \
                unnest(referenced_column_names) as ref_column, \
                constraint_name as name \
             FROM duckdb_constraints() \
             WHERE database_name = current_database() AND constraint_type = 'FOREIGN KEY' AND schema_name = ?",
        )
        .map_err(|e| e.to_string())?;

    let iter = stmt
        .query_map([schema], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;

    let mut result: HashMap<String, Vec<JsonValue>> = HashMap::new();
    for row in iter {
        match row {
            Ok((table_name, column_name, ref_table, ref_column, name)) => {
                result.entry(table_name).or_default().push(json!({
                    "name": name,
                    "column_name": column_name,
                    "ref_table": ref_table,
                    "ref_column": ref_column,
                    "on_delete": null,
                    "on_update": null,
                }));
            }
            Err(_) => continue,
        }
    }
    Ok(json!(result))
}

fn get_schema_snapshot(conn: &Connection, schema: &str) -> Result<JsonValue, String> {
    let tables_json = get_tables(conn, schema)?;
    let table_names: Vec<String> = tables_json
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .filter_map(|t| t["name"].as_str().map(String::from))
        .collect();

    let mut snapshots = Vec::new();
    for name in &table_names {
        let columns = get_columns(conn, name, schema)?;
        let fks = get_foreign_keys(conn, name, schema)?;
        snapshots.push(json!({
            "name": name,
            "columns": columns,
            "foreign_keys": fks,
        }));
    }
    Ok(json!(snapshots))
}

// ---------------------------------------------------------------------------
// Value conversion
// ---------------------------------------------------------------------------

/// Splits a DuckDB temporal value into whole seconds and nanoseconds.
fn split_time_unit(unit: TimeUnit, value: i64) -> Option<(i64, u32)> {
    let per_second: i64 = match unit {
        TimeUnit::Second => 1,
        TimeUnit::Millisecond => 1_000,
        TimeUnit::Microsecond => 1_000_000,
        TimeUnit::Nanosecond => 1_000_000_000,
    };
    let nanos = value.rem_euclid(per_second) * (1_000_000_000 / per_second);
    Some((value.div_euclid(per_second), u32::try_from(nanos).ok()?))
}

fn duckdb_value_to_json(val: Value) -> JsonValue {
    match val {
        Value::Null => JsonValue::Null,
        Value::Boolean(b) => json!(b),
        Value::TinyInt(v) => json!(v),
        Value::SmallInt(v) => json!(v),
        Value::Int(v) => json!(v),
        Value::BigInt(v) => json!(v),
        Value::HugeInt(v) => json!(v.to_string()),
        Value::UHugeInt(v) => json!(v.to_string()),
        Value::UTinyInt(v) => json!(v),
        Value::USmallInt(v) => json!(v),
        Value::UInt(v) => json!(v),
        Value::UBigInt(v) => json!(v),
        Value::Float(v) => json!(v),
        Value::Double(v) => json!(v),
        Value::Decimal(v) => json!(v.to_string()),
        Value::Timestamp(unit, value) => match split_time_unit(unit, value)
            .and_then(|(seconds, nanos)| chrono::DateTime::from_timestamp(seconds, nanos))
        {
            Some(timestamp) => json!(timestamp.format("%Y-%m-%d %H:%M:%S%.f").to_string()),
            None => json!(value),
        },
        Value::Text(v) => json!(v),
        Value::Blob(v) => json!(format!("Blob({} bytes)", v.len())),
        Value::Geometry(v) => json!(format!("Geometry({} bytes)", v.len())),
        Value::Date32(days) => {
            let epoch = chrono::NaiveDate::from_ymd_opt(1970, 1, 1).expect("valid epoch");
            match epoch.checked_add_signed(chrono::Duration::days(i64::from(days))) {
                Some(date) => json!(date.format("%Y-%m-%d").to_string()),
                None => json!(days),
            }
        }
        Value::Time64(unit, value) => {
            match split_time_unit(unit, value).and_then(|(seconds, nanos)| {
                let seconds = u32::try_from(seconds).ok()?;
                chrono::NaiveTime::from_num_seconds_from_midnight_opt(seconds, nanos)
            }) {
                Some(time) => json!(time.format("%H:%M:%S%.f").to_string()),
                None => json!(value),
            }
        }
        Value::Interval {
            months,
            days,
            nanos,
        } => json!(format!("Interval({}m, {}d, {}ns)", months, days, nanos)),
        Value::List(vals) => JsonValue::Array(vals.into_iter().map(duckdb_value_to_json).collect()),
        Value::Enum(v) => json!(v),
        Value::Struct(map) => {
            let mut obj = serde_json::Map::new();
            for (k, v) in map.iter() {
                obj.insert(k.clone(), duckdb_value_to_json(v.clone()));
            }
            JsonValue::Object(obj)
        }
        Value::Array(vals) => {
            JsonValue::Array(vals.into_iter().map(duckdb_value_to_json).collect())
        }
        Value::Map(map) => {
            let mut obj = serde_json::Map::new();
            for (k, v) in map.iter() {
                let key_str = match duckdb_value_to_json(k.clone()) {
                    JsonValue::String(s) => s,
                    other => other.to_string(),
                };
                obj.insert(key_str, duckdb_value_to_json(v.clone()));
            }
            JsonValue::Object(obj)
        }
        Value::Union(v) => duckdb_value_to_json(*v),
        // `Value` is non-exhaustive: show variants added by future duckdb
        // releases as text instead of failing the whole row.
        other => json!(format!("{:?}", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pagination_keeps_qualified_sort_keys_in_the_original_query() {
        let conn = Connection::open_in_memory().unwrap();
        let sql = "SELECT w.city FROM (VALUES ('Roma', 22), ('Torino', 16), ('Milano', 18))
                   AS w(city, temp_c) ORDER BY w.temp_c;";
        let first = execute_query(&conn, sql, Some(2), 1).unwrap();
        assert_eq!(first["rows"], json!([["Torino"], ["Milano"]]));
        assert_eq!(first["has_more"], true);
        let second = execute_query(&conn, sql, Some(2), 2).unwrap();
        assert_eq!(second["rows"], json!([["Roma"]]));
        assert_eq!(second["has_more"], false);
    }

    #[test]
    fn metadata_uses_the_selected_catalog() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE example (local_col INT PRIMARY KEY);
            ATTACH ':memory:' AS cloud;
            CREATE TABLE cloud.example (cloud_col VARCHAR);
            CREATE TABLE cloud.cloud_only (id INT);
            USE cloud;",
        )
        .unwrap();
        let tables = get_tables(&conn, "main").unwrap();
        assert_eq!(tables.as_array().unwrap().len(), 2);
        let columns = get_columns(&conn, "example", "main").unwrap();
        assert_eq!(columns.as_array().unwrap().len(), 1);
        assert_eq!(columns[0]["name"], "cloud_col");
        assert!(get_primary_keys(&conn, "example", "main").is_empty());
    }

    #[test]
    fn date_values_are_iso_dates_and_null_stays_null() {
        assert_eq!(
            duckdb_value_to_json(Value::Date32(20_699)),
            json!("2026-09-03")
        );
        assert_eq!(duckdb_value_to_json(Value::Date32(-1)), json!("1969-12-31"));
        assert_eq!(duckdb_value_to_json(Value::Null), JsonValue::Null);

        let conn = Connection::open_in_memory().expect("open in-memory database");
        let result = execute_query(&conn, "SELECT make_date(2026, 9, 3) AS date_value", None, 1)
            .expect("query date value");
        assert_eq!(result["rows"][0][0], json!("2026-09-03"));
    }

    #[test]
    fn timestamps_and_times_are_iso_text() {
        let conn = Connection::open_in_memory().expect("open in-memory database");
        let row = |sql: &str| {
            execute_query(&conn, sql, None, 1).expect("query temporal values")["rows"][0].clone()
        };

        assert_eq!(
            row("SELECT TIMESTAMP '2026-07-13 03:33:28', \
                 TIMESTAMP '2026-07-13 03:33:28.125', \
                 TIMESTAMP '1969-12-31 23:59:59.5', \
                 TIMESTAMP_S '2026-07-13 03:33:28', \
                 TIMESTAMP_MS '2026-07-13 03:33:28.125', \
                 TIMESTAMP_NS '2026-07-13 03:33:28.000000001'"),
            json!([
                "2026-07-13 03:33:28",
                "2026-07-13 03:33:28.125",
                "1969-12-31 23:59:59.500",
                "2026-07-13 03:33:28",
                "2026-07-13 03:33:28.125",
                "2026-07-13 03:33:28.000000001"
            ])
        );
        assert_eq!(
            row("SELECT TIME '03:33:28', TIME '23:59:59.25', CAST(NULL AS TIMESTAMP)"),
            json!(["03:33:28", "23:59:59.250", null])
        );
        assert_eq!(
            duckdb_value_to_json(Value::Timestamp(TimeUnit::Second, i64::MAX)),
            json!(i64::MAX)
        );
    }

    #[test]
    fn uhugeint_values_above_i128_are_exact_strings() {
        let conn = Connection::open_in_memory().expect("open in-memory database");
        let result = execute_query(
            &conn,
            "SELECT 340282366920938463463374607431768211455::UHUGEINT AS max_value",
            None,
            1,
        )
        .expect("query uhugeint value");
        assert_eq!(
            result["rows"][0][0],
            json!("340282366920938463463374607431768211455")
        );
    }

    // DuckDB file header: 8-byte checksum, "DUCK" magic, then the storage
    // version as a little-endian u64.
    fn storage_version(path: &std::path::Path) -> u64 {
        let bytes = std::fs::read(path).expect("read database file");
        assert_eq!(&bytes[8..12], b"DUCK");
        u64::from_le_bytes(bytes[12..20].try_into().unwrap())
    }

    #[test]
    fn new_files_stay_readable_by_duckdb_1x() {
        let dir = std::env::temp_dir().join(format!("duckdb-compat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("new.duckdb");
        let _ = std::fs::remove_file(&path);

        {
            let conn = open_connection(path.to_str().unwrap()).expect("open file database");
            conn.execute_batch("CREATE TABLE t AS SELECT 42 AS answer; CHECKPOINT;")
                .expect("create table");
        }

        assert_eq!(storage_version(&path), 64);
        std::fs::remove_dir_all(&dir).ok();
    }

    const TABLE_COMMENT: &str = "Owner's résumé\n第二行";
    const COLUMN_COMMENT: &str = "Column's café\n次";

    fn connection_with_comments() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory database");
        conn.execute_batch(
            "CREATE TABLE commented_table (commented_column INTEGER, plain_column VARCHAR);\n\
             COMMENT ON TABLE commented_table IS 'Owner''s résumé\n第二行';\n\
             COMMENT ON COLUMN commented_table.commented_column IS 'Column''s café\n次';\n\
             CREATE TABLE plain_table (plain_column BOOLEAN);",
        )
        .expect("create commented and uncommented metadata fixtures");
        conn
    }

    #[test]
    fn get_tables_returns_comments_and_null_when_absent() {
        let conn = connection_with_comments();

        let tables = get_tables(&conn, "main").expect("get tables");

        assert_eq!(
            tables,
            json!([
                { "name": "commented_table", "comment": TABLE_COMMENT },
                { "name": "plain_table", "comment": null },
            ])
        );
    }

    #[test]
    fn get_columns_returns_comments_and_null_when_absent() {
        let conn = connection_with_comments();

        let columns = get_columns(&conn, "commented_table", "main").expect("get columns");

        assert_eq!(columns[0]["comment"], json!(COLUMN_COMMENT));
        assert_eq!(columns[1]["comment"], JsonValue::Null);
    }

    #[test]
    fn get_all_columns_batch_keeps_comments_consistent_with_get_columns() {
        let conn = connection_with_comments();

        let columns = get_columns(&conn, "commented_table", "main").expect("get columns");
        let all_columns = get_all_columns_batch(&conn, "main").expect("get all columns");

        assert_eq!(all_columns["commented_table"], columns);
        assert_eq!(
            all_columns["commented_table"][0]["comment"],
            json!(COLUMN_COMMENT)
        );
        assert_eq!(all_columns["plain_table"][0]["comment"], JsonValue::Null);
    }

    fn data_file_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("duckdb-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn view_rows(conn: &Connection, sql: &str) -> Vec<JsonValue> {
        run_select(conn, sql).expect("run select").1
    }

    #[test]
    fn open_data_file_exposes_each_format_as_a_view() {
        let dir = data_file_dir("data-files");
        let conn = Connection::open_in_memory().expect("open in-memory database");

        let csv = dir.join("orders.csv");
        std::fs::write(&csv, "id,name\n1,alice\n2,bob\n").unwrap();
        let tsv = dir.join("cities.tsv");
        std::fs::write(&tsv, "id\tcity\n1\tRome\n").unwrap();
        let json = dir.join("items.json");
        std::fs::write(&json, r#"[{"a":1,"b":"x"},{"a":2,"b":"y"}]"#).unwrap();
        let ndjson = dir.join("events.ndjson");
        std::fs::write(&ndjson, "{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n").unwrap();
        let parquet = dir.join("metrics.parquet");
        conn.execute_batch(&format!(
            "COPY (SELECT 7 AS value) TO {} (FORMAT parquet)",
            escape_string_literal(parquet.to_str().unwrap())
        ))
        .expect("write parquet fixture");

        for (table, path, format) in [
            ("orders", &csv, "csv"),
            ("cities", &tsv, "tsv"),
            ("items", &json, "json"),
            ("events", &ndjson, "ndjson"),
            ("metrics", &parquet, "parquet"),
        ] {
            open_data_file(&conn, table, path.to_str().unwrap(), format)
                .unwrap_or_else(|e| panic!("open {format}: {e}"));
        }

        assert_eq!(
            view_rows(&conn, "SELECT id, name FROM orders ORDER BY id"),
            vec![json!([1, "alice"]), json!([2, "bob"])]
        );
        assert_eq!(
            view_rows(&conn, "SELECT id, city FROM cities"),
            vec![json!([1, "Rome"])]
        );
        assert_eq!(
            view_rows(&conn, "SELECT b FROM items WHERE a = 2"),
            vec![json!(["y"])]
        );
        assert_eq!(
            view_rows(&conn, "SELECT count(*) FROM events"),
            vec![json!([3])]
        );
        assert_eq!(
            view_rows(&conn, "SELECT value FROM metrics"),
            vec![json!([7])]
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn open_data_file_replaces_a_view_and_quotes_names_and_paths() {
        let dir = data_file_dir("data-file's dir");
        let conn = Connection::open_in_memory().expect("open in-memory database");
        let first = dir.join("first.csv");
        std::fs::write(&first, "n\n1\n").unwrap();
        let second = dir.join("second.csv");
        std::fs::write(&second, "n\n2\n").unwrap();

        open_data_file(&conn, "my \"file\"", first.to_str().unwrap(), "csv").expect("open first");
        open_data_file(&conn, "my \"file\"", second.to_str().unwrap(), "csv").expect("reopen");

        assert_eq!(
            view_rows(&conn, "SELECT n FROM \"my \"\"file\"\"\""),
            vec![json!([2])]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn open_data_file_rejects_unknown_formats_and_missing_input() {
        let conn = Connection::open_in_memory().expect("open in-memory database");

        let unsupported = open_data_file(&conn, "t", "/tmp/file.xlsx", "xlsx").unwrap_err();
        assert!(unsupported.contains("Unsupported data file format 'xlsx'"));
        assert!(open_data_file(&conn, "", "/tmp/file.csv", "csv").is_err());
        assert!(open_data_file(&conn, "t", "", "csv").is_err());
        assert!(
            open_data_file(&conn, "t", "/nonexistent/missing.csv", "csv")
                .unwrap_err()
                .starts_with("Failed to open data file")
        );
    }

    #[test]
    fn manifest_declares_every_supported_data_file_format() {
        let manifest: JsonValue =
            serde_json::from_str(include_str!("../.tabularium")).expect("parse manifest");
        let declared: Vec<&str> = manifest["capabilities"]["data_files"]
            .as_array()
            .expect("data_files capability")
            .iter()
            .map(|format| format.as_str().expect("format name"))
            .collect();

        assert_eq!(declared, DATA_FILE_FORMATS);
        for format in declared {
            assert!(data_file_relation("/tmp/file", format).is_ok());
        }
    }

    #[test]
    fn get_views_lists_user_views_without_duckdb_internal_ones() {
        let conn = Connection::open_in_memory().expect("open in-memory database");
        conn.execute_batch("CREATE VIEW recent AS SELECT 1 AS id")
            .expect("create view");

        let views = get_views(&conn, "main").expect("get views");

        assert_eq!(views, json!([{"name": "recent", "definition": null}]));
    }
}
