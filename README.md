<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/TabularisDB/tabularis/main/.github/assets/banner-dark.png" />
    <img src="https://raw.githubusercontent.com/TabularisDB/tabularis/main/.github/assets/banner-light.png" alt="tabularis — the database client your AI agent can actually use" width="600" />
  </picture>

  <br/>

  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/TabularisDB/tabularis-duckdb-plugin/main/assets/duckdb-banner-dark.png" />
    <img src="https://raw.githubusercontent.com/TabularisDB/tabularis-duckdb-plugin/main/assets/duckdb-banner-light.png" alt="Native DuckDB support" width="600" />
  </picture>
</div>

# tabularis-duckdb-plugin

<p align="center">

![Latest release](https://img.shields.io/github/release/debba/tabularis-duckdb-plugin.svg?style=flat)
![Downloads](https://img.shields.io/github/downloads/debba/tabularis-duckdb-plugin/total.svg?style=flat)
![Build & Release](https://github.com/debba/tabularis-duckdb-plugin/workflows/Release/badge.svg)
[![Discord](https://img.shields.io/discord/1502944695808950282?color=5865F2&logo=discord&logoColor=white)](https://discord.com/invite/K2hmhfHRSt)

</p>

A [DuckDB](https://duckdb.org/) plugin for [Tabularis](https://github.com/debba/tabularis), the lightweight database management tool.

This plugin enables Tabularis to work with DuckDB databases — local files, in-memory databases, and MotherDuck — providing full schema inspection, CRUD operations, view management, and DDL generation through a JSON-RPC 2.0 over stdio interface.

**Discord** - [Join our discord server](https://discord.com/invite/K2hmhfHRSt) and chat with the maintainers.

## Table of Contents

- [Features](#features)
- [Connect to MotherDuck](#connect-to-motherduck)
- [Supported DuckDB Data Types](#supported-duckdb-data-types)
- [Installation](#installation)
  - [Automatic (via Tabularis)](#automatic-via-tabularis)
  - [Manual Installation](#manual-installation)
- [How It Works](#how-it-works)
- [Supported Operations](#supported-operations)
- [Building from Source](#building-from-source)
- [Development](#development)
- [Changelog](#changelog)
- [License](#license)

## Features

- **File-based & In-memory databases** — Open `.duckdb` files or work with ephemeral in-memory databases. Pick **In-memory** in the connection form (or enter `:memory:` as the file path) for a temporary database; it lives in the plugin process and is discarded when Tabularis closes.
- **Data files** — Open a CSV, TSV, JSON, NDJSON or Parquet file as a table with **Open data file…** in Tabularis. The file is exposed as a view that scans it on every query: nothing is copied and no handle stays open between queries.
- **Schema Inspection** — Browse tables, columns, primary keys, foreign keys, and indexes.
- **View Management** — Create, alter, drop, and inspect views with full metadata.
- **SQL Execution** — Run any SQL query with automatic pagination for SELECT statements.
- **Inline Editing** — Insert, update, and delete records directly from the Tabularis data grid.
- **DDL Generation** — Generate CREATE TABLE, ALTER TABLE, CREATE INDEX, and FOREIGN KEY statements.
- **Schema Snapshot** — Fetch full schema metadata (tables, columns, foreign keys) in a single call.
- **BLOB Support** — Handle binary data with base64 encoding and file reference wire formats.
- **Complex Types** — Full support for DuckDB-specific types: LIST, MAP, STRUCT, UNION, ENUM, and more.
- **Bundled DuckDB** — Statically embeds the local DuckDB engine.
- **Cross-platform** — Pre-built binaries for Linux (x86_64, aarch64), macOS (x86_64, aarch64), and Windows (x86_64).

## Connect to MotherDuck

After enabling the plugin, open **Connections → Add Connection → DuckDB**, then choose **Connect to MotherDuck**. This option requires a Tabularis host with support for the `connection-modal.actions` slot. Enter a connection name, your [MotherDuck access token](https://motherduck.com/docs/key-tasks/authenticating-and-connecting-to-motherduck/authenticating-to-motherduck/), and optionally the remote database name. Leave the database blank to use the account default. **Connect and save** opens the remote database before Tabularis saves the connection. Tabularis keeps the token in its credential store. The first connection requires network access to download the matching signed DuckDB extension.

To open a local file or start an in-memory database, use **Add Connection → DuckDB**.

## Supported DuckDB Data Types

| Category | Types |
|---|---|
| **Numeric** | TINYINT, SMALLINT, INTEGER, BIGINT, HUGEINT, UTINYINT, USMALLINT, UINTEGER, UBIGINT, UHUGEINT, FLOAT, DOUBLE, DECIMAL |
| **String** | VARCHAR, TEXT, UUID, ENUM |
| **Date/Time** | DATE, TIME, TIMESTAMP, TIMESTAMP WITH TIME ZONE, TIMESTAMP_NS, TIMESTAMP_MS, TIMESTAMP_S, TIME WITH TIME ZONE, INTERVAL |
| **Binary** | BLOB |
| **JSON** | JSON |
| **Composite** | LIST, MAP, STRUCT, UNION |
| **Other** | BOOLEAN, BIT |

## Installation

### Automatic (via Tabularis)

If your version of Tabularis supports plugin management, the DuckDB plugin can be installed directly from the application.

### Manual Installation

1. Download the latest release for your platform from the [Releases page](https://github.com/TabularisDB/tabularis-duckdb-plugin/releases).
2. Extract the archive.
3. Copy `tabularis-duckdb-plugin` (or `tabularis-duckdb-plugin.exe` on Windows), `.tabularium`, and the `ui/` folder into the Tabularis plugins directory:

   | OS | Plugins Directory |
   |---|---|
   | **Linux** | `~/.local/share/tabularis/plugins/duckdb/` |
   | **macOS** | `~/Library/Application Support/com.debba.tabularis/plugins/duckdb/` |
   | **Windows** | `%APPDATA%\com.debba.tabularis\plugins\duckdb\` |

4. Restart Tabularis.

## How It Works

The plugin is a standalone Rust binary that communicates with Tabularis through **JSON-RPC 2.0 over stdio**:

1. Tabularis spawns the plugin as a child process.
2. Requests are sent as newline-delimited JSON-RPC messages to the plugin's `stdin`.
3. Responses are written to `stdout` in the same format.

Local database operations run inside the plugin process. MotherDuck connections use the signed MotherDuck extension over the network.

## Supported Operations

| Method | Description |
|---|---|
| `test_connection` | Verify database connectivity |
| `get_databases` | List databases |
| `get_schemas` | List schemas |
| `get_tables` | List tables in a schema |
| `get_columns` | Get column metadata for a table |
| `get_foreign_keys` | Get foreign key constraints |
| `get_indexes` | Get indexes for a table |
| `get_views` | List all views |
| `get_view_definition` | Get SQL definition of a view |
| `get_view_columns` | Get columns for a view |
| `create_view` | Create a new view |
| `alter_view` | Modify an existing view |
| `drop_view` | Drop a view |
| `open_data_file` | Expose a CSV, TSV, JSON, NDJSON or Parquet file as a view |
| `execute_query` | Execute SQL with pagination support |
| `insert_record` | Insert a new row |
| `update_record` | Update a cell by primary key |
| `delete_record` | Delete a row by primary key |
| `get_schema_snapshot` | Full schema dump in one call |
| `get_all_columns_batch` | All columns for all tables |
| `get_all_foreign_keys_batch` | All foreign keys for all tables |
| `get_create_table_sql` | Generate CREATE TABLE DDL |
| `get_add_column_sql` | Generate ADD COLUMN DDL |
| `get_alter_column_sql` | Generate ALTER COLUMN DDL |
| `get_create_index_sql` | Generate CREATE INDEX DDL |
| `get_create_foreign_key_sql` | Generate FOREIGN KEY DDL |
| `drop_index` | Drop an index |
| `drop_foreign_key` | Drop a foreign key constraint |

## Building from Source

### Prerequisites

- [Rust](https://www.rust-lang.org/tools/install) (edition 2021)

### Build

```bash
cargo build --release
```

The binary will be located at `target/release/tabularis-duckdb-plugin`.

### Install Locally

A convenience script is provided to build and copy the plugin to the Tabularis plugins directory:

```bash
./sync.sh
```

## Development

### Testing the Plugin

Two development binaries are included for testing:

**Direct DuckDB test:**

```bash
cargo run --bin test
```

**Simulated Tabularis integration test** (spawns the plugin and sends JSON-RPC requests via stdio):

```bash
cargo run --bin test_plugin
```

To run the read-only MotherDuck integration test, export a test account token as `MOTHERDUCK_TOKEN` and run:

```bash
cargo test --locked opens_a_real_remote_catalog -- --ignored
```

### Tech Stack

- **Language:** Rust (edition 2021)
- **Database:** [DuckDB](https://duckdb.org/) v2.0.1 (bundled/statically linked)
- **Serialization:** serde + serde_json
- **Protocol:** JSON-RPC 2.0 over stdio

## [Changelog](./CHANGELOG.md)

## License

Apache License 2.0
