use duckdb::Connection;
use serde_json::{json, Value};

const CONNECTION_ERROR: &str =
    "Could not connect to MotherDuck. Check the access token, database name, and network access.";

fn database_name(catalog: &str) -> Result<&str, String> {
    // MotherDuck interprets '?' as connection options and '/' as a path.
    if catalog
        .chars()
        .any(|c| c.is_control() || matches!(c, '?' | '#' | '/' | '\\' | '&' | '%'))
    {
        return Err(
            "Enter a MotherDuck database name without a path or connection options.".into(),
        );
    }
    Ok(catalog)
}

pub fn open(catalog: &str, token: &str) -> Result<Connection, String> {
    let catalog = database_name(catalog)?;
    if token.is_empty() {
        return Err("A MotherDuck access token is required.".into());
    }
    // JWTs use base64url. Reject delimiters rather than accepting a second URI option.
    if !token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err("Invalid MotherDuck access token.".into());
    }
    // Driver errors may quote the complete URI, including the credential.
    Connection::open(format!("md:{catalog}?motherduck_token={token}"))
        .map_err(|_| CONNECTION_ERROR.to_owned())
}

pub fn import(request: &Value) -> Result<Value, String> {
    if request["context"]["scope"] != "account"
        || request["context"]["plugin_id"] != "duckdb"
        || request["method"] != "account_import"
    {
        return Err("Unsupported DuckDB extension request.".into());
    }
    let args = &request["args"];
    let secrets = &request["secrets"];
    // Another open Connections window can replace the provider credentials between
    // connect() and importConnection(). Never import with a different token.
    let attempt = args["attempt"].as_str().filter(|s| !s.is_empty());
    if attempt.is_none() || attempt != secrets["attempt"].as_str() {
        return Err("The MotherDuck credentials changed. Please connect again.".into());
    }
    let name = args["name"].as_str().unwrap_or("").trim();
    if name.is_empty() || name.len() > 256 {
        return Err("Enter a connection name of up to 256 bytes.".into());
    }
    let catalog = args["database"].as_str().unwrap_or("").trim();
    let token = secrets["token"].as_str().unwrap_or("");
    let _verified = open(catalog, token)?;
    // A MotherDuck client uses no local database file. The host can validate
    // its memory workspace and stores the password under the saved connection ID.
    Ok(json!({
        "name": name, "secrets": {},
        "params": {"driver": "duckdb", "database": ":memory:",
                   "host": format!("md:{catalog}"), "password": token}
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a MotherDuck test account and network access"]
    fn opens_a_real_remote_catalog() {
        let token = std::env::var("MOTHERDUCK_TOKEN").expect("set MOTHERDUCK_TOKEN");
        let conn = open("", &token).expect("connect to MotherDuck");
        let kind: String = conn
            .query_row(
                "SELECT type FROM duckdb_databases() WHERE database_name = current_database()",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(kind, "motherduck");
    }

    #[test]
    fn rejects_uri_options_and_never_echoes_credentials() {
        for (database, token) in [
            ("db?motherduck_token=secret", "valid"),
            ("db", "secret&another=option"),
            ("db", ""),
        ] {
            let error = open(database, token).expect_err("invalid connection");
            assert!(!error.contains("secret"));
        }
    }

    #[test]
    fn import_is_reserved_to_the_matching_account_request() {
        let mut request = json!({
            "method": "account_import", "context": {"plugin_id": "duckdb", "scope": "connection"},
            "args": {"attempt": "one"}, "secrets": {"attempt": "two", "token": "secret"}
        });
        assert!(import(&request).unwrap_err().contains("Unsupported"));
        request["context"]["scope"] = json!("account");
        assert!(import(&request)
            .unwrap_err()
            .contains("credentials changed"));
    }
}
