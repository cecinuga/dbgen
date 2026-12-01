# dbgen

Fills a database with synthetic data, to stress-test whatever reads it at growing volumes. The schema comes from
your DDL files (e.g. a migrations directory) or from the database itself; you set the rows per table. Keys are
unique, references resolve, CHECK constraints hold, and the same seed always gives the same data. No production
data is used, and the schema is only changed by `apply`, or by `generate` on an empty database.

| Database | URL | Bulk loading |
|---|---|---|
| PostgreSQL | `postgres://user:password@host:5432/database` | `COPY ... FROM STDIN` per batch |
| MySQL, MariaDB | `mysql://user:password@host:3306/database` | multi-row `INSERT`s, one transaction per batch |
| SQLite | `sqlite:path/to/file.db` | multi-row `INSERT`s, one transaction per batch |
| ClickHouse | `http://user:password@host:8123/database` | `INSERT ... FORMAT RowBinary` over HTTP per batch |

Main use: the reporting DWH on ClickHouse ([examples/reporting/](examples/reporting/)). [examples/shop/](examples/shop/)
has a small shop schema for each database.

## Quick start

```bash
make release                                                         # bin/dbgen (builds in Docker if host Rust < 1.100)
bin/dbgen inspect  -c examples/shop/sqlite.yaml                      # schema and plan, no database needed
bin/dbgen apply    -c examples/shop/sqlite.yaml --create-database    # create the database, run the DDL
bin/dbgen validate -c examples/shop/sqlite.yaml                      # check everything, write nothing
bin/dbgen generate -c examples/shop/sqlite.yaml --verify             # load, then verify
```

`docker compose up -d` starts PostgreSQL (15432), MySQL (13306) and ClickHouse (18123) for the other
`examples/shop/*.yaml`. Against a database that already has its schema, no configuration file is needed:

```bash
bin/dbgen generate -d postgres://dbgen:dbgen@localhost:15432/shop --default-rows 1000 -r countries=existing --verify
bin/dbgen init     -d postgres://dbgen:dbgen@localhost:15432/shop -o dbgen.yaml     # starting configuration
```

`make help` lists every target: `build`/`release`, `release-native` (this CPU only), `run ARGS="..."`,
`test`/`test-all`, `lint`/`doc`, `analyze`/`security`, `image`/`install`. With rustup, `cargo build --release` works
too ([rust-toolchain.toml](rust-toolchain.toml) pins Rust 1.100). SQLite is compiled in.

The Docker image (`make image`) runs unprivileged; `schema` paths must be inside the mount:

```bash
docker run --rm --network host --user "$(id -u):$(id -g)" -v "$PWD:/work" -w /work dbgen generate -c dbgen.yaml
```

## Commands

| Command | What it does | Database |
|---|---|---|
| `inspect` | Prints the schema, and the plan if there are row targets. `-o FILE` writes the DDL as one script; without `--schema` this dumps a live schema. `--json` for JSON. | Read schema |
| `init` | Writes a configuration listing every table (`--rows N`, `-o FILE`, `--force`). | Read schema |
| `validate` | Checks settings against schema and database, generates sample rows, prints the plan. | Read |
| `apply` | Runs every DDL statement as written (`--create-database`). Re-runs succeed only if the DDL is idempotent. | Written |
| `generate` | Loads rows. Resumes interrupted runs. Runs the DDL first on an empty database. | Written |
| `verify` | Checks row counts, unique keys, references and CHECKs. | Read |

Flags override the configuration file:

| Flag | Setting |
|---|---|
| `-c, --config FILE` | Configuration (YAML/JSON). Default: `./dbgen.yaml` if present. |
| `-d, --database URL` (or `DBGEN_DATABASE`), `--dialect NAME` | `database`, `dialect` |
| `-s, --schema PATH` (repeatable) | `schema`. None: read from the database. |
| `-r, --rows TABLE=N` (repeatable or comma-separated; `N` may be `existing`/`skip`) | an entry of `tables` |
| `--default-rows`, `--seed`, `--history-days`, `--end-time`, `--null-rate`, `--batch-size`, `-w, --workers`, `--table-concurrency`, `--max-retries`, `--state-file` | the `generation` key of the same name |
| `--strict-tables` | `generation.missing_tables: error` |
| `generate`: `--fresh` | **Empties every generated table first.** |
| `generate`: `--dry-run`, `--verify`, `--no-progress`, `--report FILE` | Plan only; verify after load; log lines instead of bars; JSON summary (also on `verify`) |

Flag paths are relative to the current directory, configuration paths to the file. `--log-level` (or `DBGEN_LOG`,
accepts filters like `dbgen=debug,info`) and `--log-format pretty|json`. Logs go to stderr; plan, summary and check
results to stdout.

## Configuration

Every key is optional; unknown keys are errors. Examples: [examples/shop/](examples/shop/),
[examples/reporting/dbgen.yaml](examples/reporting/dbgen.yaml).

```yaml
database: "postgres://app:${PG_PASSWORD}@localhost:15432/shop"   # ${VAR} from the environment; unset is an error
schema: migrations/                                               # files or directories; omit to read the database

generation:
  seed: 7
  history_days: 90
  end_time: "2026-01-01"

tables:
  customers: 2000
  orders: 20000
  countries: existing

columns:
  orders.channel: { values: [store, web, app], weights: [2, 5, 3] }
```

### `database`

- PostgreSQL: `postgres://`, `postgresql://`, or libpq `key=value` with `dialect: postgres`. Uses the current schema.
- MySQL: `mysql://`, `mariadb://`.
- SQLite: `sqlite:path`, `sqlite://path`, `sqlite:///absolute/path`; relative to the configuration file.
- ClickHouse: `http://`, `https://`, `clickhouse://`. HTTP interface only (ports 9000/9440 refused). `https://`,
  `?secure=true` or port 8443 use TLS.
- PostgreSQL and MySQL connect without TLS; `sslmode=require` or stricter is refused.
- Without `database`, a configuration can still be inspected if it sets `dialect`.

### `schema`

Statements are applied in order. A directory contributes its `*.sql` files sorted by name, or only `*.up.sql` if
any exist. dbgen tracks `CREATE TABLE` (incl. `LIKE`, `AS`), `ALTER TABLE`, `CREATE UNIQUE INDEX`, `DROP`/`RENAME`,
and PostgreSQL enums and domains. An `INSERT` marks its table as seeded reference data; a ClickHouse
`CREATE MATERIALIZED VIEW ... TO target` marks the target as view-written. Everything else is ignored
(`inspect` lists it).

- **Empty database:** `generate` runs the whole DDL first, like `apply`. The database must exist. A database holding
  only some of the tables is refused; if a statement fails, empty the database before retrying. `validate` and
  `--dry-run` write nothing and skip checks on references to non-generated tables, unreadable until the DDL runs.
- **No `schema`:** the DDL is read from the database (PostgreSQL catalogs, MySQL `SHOW CREATE TABLE`, SQLite
  `sqlite_schema`, ClickHouse `system.tables`). Seeded tables cannot be detected: mark them `existing`. `apply`
  needs DDL files.

### `generation`

| Key | Default | Meaning |
|---|---|---|
| `seed` | `42` | Same seed, DDL, configuration and window give identical data. |
| `history_days` | `365` | Length of the time window. |
| `end_time` | 00:00 UTC today | Window end. Set it for identical data across days. |
| `null_rate` | `0.1` | Share of NULLs in nullable columns. |
| `infer_relations` | `true` | Infer references from column names. |
| `fill_defaults` | `false` | Generate columns that have a `DEFAULT`. |
| `missing_tables` | `warn` | Unlisted tables: `warn` leaves them alone, `error` refuses to run. |
| `default_rows` | none | Rows for every unlisted table. |
| `max_repair_steps` | `200` | Search steps per row to satisfy CHECKs. |
| `max_existing_rows` | `1000000` | Rows read from each referenced, non-generated table. |
| `batch_size` | `100000` | Rows per atomic batch. |
| `workers` | `4` | Writing connections (SQLite: 1). |
| `table_concurrency` | `2` | Tables of one dependency level loaded at once. |
| `generator_threads` | `min(workers, CPUs)` | Threads generating and encoding rows. |
| `queue_depth` | `2 × workers` | Encoded batches waiting; bounds memory. |
| `max_retries` | `5` | Attempts per batch, transient failures only. |
| `http_timeout_secs` | `300` | ClickHouse request timeout. |
| `state_file` | see [Resuming](#resuming) | Resume state location. |
| `progress_interval_secs` | `10` | Interval between progress log lines. |

`batch_size`, `workers` and concurrency settings never change the data.

### `tables`

A number generates exactly that many rows; `existing` is never written but read when referenced; `skip`, `0` or
empty is never touched. Unlisted tables: seeded tables and materialized-view targets are `existing`; ClickHouse
`Null`/`Distributed` tables are skipped; others get `default_rows`, else are `existing` with a warning (error with
`missing_tables: error`).

### Relations

A relation makes a child column point at an existing parent row. Sources, first wins:

1. `relations` in the configuration.
2. `FOREIGN KEY`/`REFERENCES` in the DDL (no columns: the parent's primary key).
3. Column names (`infer_relations`): `*_id`, `*_key`, `*_uuid`, `*_code` naming a table, optionally `dim_`/`fact_`
   prefixed, singular or plural. Leading words are a role: `acknowledger_staff_key` → `dim_staff.staff_key`.

`dbgen inspect` shows each relation and its source. On ClickHouse (no foreign keys), declare the non-obvious ones and
drop wrong inferences:

```yaml
relations:
  - "orders.customer_id -> customers.customer_id"
  - "fact_alarms.(sla_category, sla_priority) -> dim_alarm_sla_target.(category_name, priority_name)"
  - { from: "fact_alarms.patient_key", to: "dim_patient.patient_key", distribution: skewed, skew: 2 }
ignore_relations: ["orders.parent_id"]
```

- `distribution`: `uniform` (default) or `skewed` (`skew`, default `1.5`; higher concentrates more).
- A parent with no rows leaves a nullable child NULL; a non-nullable one fails validation.
- Self-references form an acyclic hierarchy; the first row is the root (NULL unless the column is NOT NULL).
- **Chained references:** if a row references several tables and one leads to another, the second follows the first
  (a location's room is its bed's room, its floor that room's floor). Shortest chain wins; chains through
  `current_*` columns only as a last resort; ties follow the first and warn; chains go through generated tables
  only. A follower is NULL only when what it follows is NULL, and ignores its own `distribution`/`skew`. Override
  with `via: column` or `via: none`.

### `columns`

Settings under `table.column`:

| Setting | Effect |
|---|---|
| `values: [...]`, `weights: [...]` | Weighted pick from a list. |
| `range: [lo, hi]` | Inclusive bounds: numbers, dates or timestamps. |
| `value: v` | Constant (may be `null`). |
| `null_rate: 0.3` | Share of NULLs. |
| `kind: email` | `first_name`, `last_name`, `full_name`, `email`, `phone`, `city`, `country`, `address`, `postal_code`, `url`, `sentence`, `word`, `code`, `uuid`, `json`, `ip`. |
| `unique: true` | All distinct; fails validation if the type is too small. |
| `generate: false` | Left to the database (default or NULL). |
| `after: col`, `gap: [min, max]` | Follows `col` by a gap like `[10s, 30m]` (`us`, `ms`, `s`, `m`, `h`, `d`, `w`). |
| `length: [min, max]` | Array or map length. |

Without settings: text and number ranges are guessed from the column name; dates fall in the window (birth dates in
the past); enums use their declared values; on ClickHouse the partition column follows row order. Keys (primary,
unique, `id`/`*_id`/`*_key`/`*_uuid`, ClickHouse merging sorting keys) are unique by construction, composite ones
enumerated without repeats. Serial/identity keys are generated too; PostgreSQL sequences are moved past them after
the load. Other `DEFAULT` columns are left to the database unless a key, reference or CHECK involves them; generated
columns are never inserted; ClickHouse control columns get `is_deleted = 0`, `sign = 1`. CHECKs shape values
(`c = expr`, `IN`, comparisons, `end > start`), with a repair search for the rest.

## Guarantees

- Keys are unique, references hit existing parents, CHECKs hold. PostgreSQL, MySQL and SQLite also enforce foreign
  keys during the load.
- Row `i` depends only on the seed and `i`: not on `batch_size`, `workers` or interruptions.
- **Structure, not domain:** an alarm's `patient_key` is a valid patient, but not necessarily one in that bed at that
  time.

## Loading

| | PostgreSQL | MySQL | SQLite | ClickHouse |
|---|---|---|---|---|
| Order | Parents first | Parents first | Parents first | Any |
| Writers | `workers` | `workers` | One | `workers` |
| Session | `TIME ZONE 'UTC'` | `time_zone '+00:00'` | `foreign_keys = ON` | |
| After load | Sequences, `ANALYZE` | `ANALYZE TABLE` | `ANALYZE` | |
| Live column types | Must exist | Must exist | Must exist | Must match the DDL exactly |

With foreign keys, each dependency level starts after the previous commits; self-referencing tables load one batch
at a time. Every batch is atomic.

## Resuming

Run the same command again; only uncommitted batches are inserted.

- Ctrl-C once: finish in-flight batches, save state, print summary. Twice: exit immediately.
- State: `.dbgen/<host>_<port>_<database>.json` (or `sqlite_<file>`) next to the configuration.
- A table whose count differs from the state is reloaded with a warning, plus its dependents where foreign keys are
  enforced.
- Refuses to resume if seed, batch size, window, targets, DDL, relations or column settings changed, and refuses to
  write into non-empty generated tables without a state. Restore the configuration or use `--fresh`.
- Transient failures (deadlocks, lost connections, ClickHouse "too many parts"/memory) retry with 1–32 s backoff. A
  retry after the server stored the rows duplicates them: the table shows `Mismatch` and is reloaded next run.

## Monitoring and verification

A terminal gets progress bars; otherwise (CI, `nohup`, `--no-progress`) periodic log lines. In the summary,
`Inserted` `20,000+30,000` means 30,000 came from an earlier run; `Final` is an exact `COUNT(*)`; `Rows/s` is per
table with shared workers (use the total); `Status` is `Success`, `Mismatch` or `Incomplete`.

Checks (one query each, full scans): `rows.TABLE`, `unique.TABLE.(KEY)`, `collapse.TABLE` (ClickHouse merges),
`check.TABLE.NAME`, `reference.CHILD.COLS -> PARENT.COLS`. `SKIP` means an empty child table; `FAIL`/`ERROR` exit 1.

| Exit code | Meaning |
|---|---|
| 0 | Success |
| 1 | Load or verification failed |
| 2 | Invalid configuration, DDL or plan |
| 3 | Cannot connect |
| 130 | Interrupted, resumable |

## Reporting stress series

The configurations read the DDL from `../reporting-etl-service/sql/migrations`.

| Configuration | Target |
|---|---|
| [examples/reporting/dbgen.yaml](examples/reporting/dbgen.yaml) | `reporting_dwh` on the local `docker compose` ClickHouse |
| [examples/reporting/reporting-test.yaml](examples/reporting/reporting-test.yaml) | REPORTING-TEST ClickHouse on `localhost:8125`, password in `CH_PASSWORD` |
| [examples/reporting/stress/](examples/reporting/stress/) `stress-N.yaml` | `reporting_stress_N`, so datasets coexist |

| Configuration | Rows per fact table | Total rows |
|---|---|---|
| `stress-1` | 50,000 | 750,927 |
| `stress-2` | 150,000 | 2,250,927 |
| `stress-3` | 500,000 | 7,500,927 |
| `stress-4` | 1,500,000 | 22,500,927 |
| `stress-5` | 5,000,000 | 75,000,927 |
| `stress-6` | 3,000,000 | 45,000,927 |

Totals are 15 fact tables plus 927 dimension rows. `stress-5` is larger than `stress-6`.

```bash
scripts/run-stress-suite.sh examples/reporting/stress/*.yaml
scripts/run-stress-suite.sh --no-verify examples/reporting/stress/stress-5.yaml
```

The script applies the DDL, **empties the generated tables of each target**, stops at the first failure, and writes
reports and logs to `reports/` (`BIN` and `REPORTS` override the binary and the directory). It works with any
configuration.

## Testing and quality

```bash
make test             # unit and SQLite conformance tests, no server
make test-all         # every test, starting the docker-compose servers as needed
make test-postgres    # one connector (also test-mysql, test-sqlite, test-clickhouse)
```

`PG_URL`, `MYSQL_URL`, `CH_URL` point the tests at other servers. Every connector runs the same conformance suite
([tests/common/mod.rs](tests/common/mod.rs)) over [tests/fixtures/](tests/fixtures/); tests only touch databases named
`dbgen_it_*_test`.

`make analyze` runs rustfmt, Prettier, clippy, rustdoc and cargo-machete; `make security` runs cargo-audit,
cargo-deny ([deny.toml](deny.toml)), Gitleaks and Trivy; `make ci` runs lints, docs, every test, `audit` and `deny`.
Missing tools are fetched on first use. Use `make -k` to see every failure.

## Performance

Indicative, one workstation, local Docker databases, shop examples, 4 workers: ClickHouse ~400k rows/s, SQLite
~170k, PostgreSQL ~73k, MySQL ~23k. `stress-1` on ClickHouse: ~820k rows/s. Memory is bounded by
`(queue_depth + workers + generator_threads) × encoded batch size`.

## Known limitations

- No TLS to PostgreSQL and MySQL; use a tunnel.
- CHECKs using functions dbgen cannot evaluate are left to the database, and a rejected row fails the load.
- Ungeneratable types (PostgreSQL `interval`, `time`, ranges, geometric; ClickHouse aggregate states) are NULL or
  default, otherwise validation fails.
- SQLite stores decimals as floats, so exact-decimal CHECKs can fail.
- Keys with expressions (`lower(email)`, `ORDER BY toDate(ts)`) are not guaranteed unique; `validate` warns.
- Statements split at `;`, except inside PostgreSQL dollar quotes and `CREATE TRIGGER ... BEGIN ... END`; MySQL
  `DELIMITER` is not supported.
- Schemas read from the database cannot identify seeded tables; PostgreSQL/MySQL report primary-key columns as
  `NOT NULL`, and MySQL `TINYINT(1)` as boolean.
- PostgreSQL domain CHECKs are not evaluated; constrain such columns under `columns`.

## Extending

Each connector is a Cargo feature, all on by default:
`cargo build --release --no-default-features --features postgres,sqlite`. A new database is one module under
[src/connectors/](src/connectors/); see [docs/CONNECTORS.md](docs/CONNECTORS.md). [src/lib.rs](src/lib.rs) shows how
the modules fit together.
