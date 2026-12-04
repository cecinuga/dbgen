use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use tracing_subscriber::EnvFilter;

use dbgen::config::{Config, Overrides};
use dbgen::dialect::Dialect;
use dbgen::error::Result;
use dbgen::progress::LogWriter;
use dbgen::run::{self, GenerateOptions};

/// Database-agnostic synthetic data generator: reads a schema (from DDL files or from the
/// database itself), generates rows that satisfy it (keys, references, CHECK constraints)
/// and bulk-loads them into PostgreSQL, MySQL, SQLite or ClickHouse.
///
/// Settings come from a configuration file (YAML or JSON, `dbgen.yaml` by default); the
/// flags below override its database, schema and row targets. Without a file, they are
/// enough:
///
///   dbgen generate -d postgres://user:pass@localhost/shop --default-rows 1000 --verify
///
/// Exit codes: 0 success, 1 load or verification failure, 2 invalid configuration or
/// schema, 3 connection failure, 130 interrupted (resumable).
#[derive(Parser)]
#[command(version, about, long_about, max_term_width = 100)]
struct Cli {
    /// Log level, or a tracing filter such as `dbgen=debug,info`.
    #[arg(long, global = true, default_value = "info", env = "DBGEN_LOG", help_heading = "Logging")]
    log_level: String,

    #[command(subcommand)]
    command: Command,
}

/// Where the settings, the schema and the data go.
#[derive(Args)]
#[command(next_help_heading = "Target")]
struct Target {
    /// Configuration file, YAML or JSON. Default: dbgen.yaml in the current directory, if any.
    #[arg(short, long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Database URL: postgres://, mysql://, sqlite:, clickhouse:// or http(s)://. Overrides `database`.
    #[arg(short, long, value_name = "URL", env = "DBGEN_DATABASE", hide_env_values = true)]
    database: Option<String>,

    /// SQL dialect of the schema. Default: from the database URL.
    #[arg(long, value_name = "NAME")]
    dialect: Option<Dialect>,

    /// DDL file or directory, repeatable; overrides `schema`. Without any, the schema is read
    /// from the database.
    #[arg(short, long = "schema", value_name = "PATH")]
    schema: Vec<PathBuf>,
}

/// How many rows. Every other generation setting is a key of the configuration file.
#[derive(Args)]
#[command(next_help_heading = "Rows")]
struct Rows {
    /// Rows of a table: TABLE=N, TABLE=existing or TABLE=skip. Repeatable or comma-separated.
    #[arg(short, long = "rows", value_name = "TABLE=N", value_delimiter = ',')]
    rows: Vec<String>,

    /// Rows for every table that `tables` and --rows do not list.
    #[arg(long, value_name = "N")]
    default_rows: Option<u64>,
}

#[derive(Subcommand)]
enum Command {
    /// Print the schema, and the generation plan when there are row targets. Needs the
    /// database only when the schema is read from it.
    Inspect {
        #[command(flatten)]
        target: Target,
        #[command(flatten)]
        rows: Rows,
        /// Print the schema as JSON.
        #[arg(long, help_heading = "Output")]
        json: bool,
        /// Also write the schema's DDL to FILE as one SQL script, replacing it if it exists.
        /// Read from the database, this dumps the schema of a live database.
        #[arg(short, long, value_name = "FILE", help_heading = "Output")]
        output: Option<PathBuf>,
    },
    /// Write a starting configuration listing every table of the schema.
    Init {
        #[command(flatten)]
        target: Target,
        /// Rows to propose for each table.
        #[arg(long, value_name = "N", default_value_t = 1000, help_heading = "Rows")]
        default_rows: u64,
        /// Write to this file, which must not exist, instead of standard output.
        #[arg(short, long, value_name = "FILE", help_heading = "Output")]
        output: Option<PathBuf>,
    },
    /// Check the settings against the schema and the live database, generate sample rows,
    /// and print the plan. Writes nothing.
    Validate {
        #[command(flatten)]
        target: Target,
        #[command(flatten)]
        rows: Rows,
    },
    /// Generate and load the rows (resumes an interrupted run automatically). In a database
    /// with none of the tables of the DDL files, runs the DDL first.
    Generate {
        #[command(flatten)]
        target: Target,
        #[command(flatten)]
        rows: Rows,
        /// Create the database first if it does not exist.
        #[arg(long, help_heading = "Run")]
        create_database: bool,
        /// Empty every generated table first.
        #[arg(long, help_heading = "Run")]
        fresh: bool,
        /// Run the verification checks after a successful load.
        #[arg(long, help_heading = "Run")]
        verify: bool,
        /// Write the summary as JSON to this file.
        #[arg(long, value_name = "FILE", help_heading = "Run")]
        report: Option<PathBuf>,
    },
    /// Check row counts, unique keys, references and CHECK constraints in the database.
    /// Writes nothing.
    Verify {
        #[command(flatten)]
        target: Target,
        #[command(flatten)]
        rows: Rows,
        /// Write the results as JSON to this file.
        #[arg(long, value_name = "FILE", help_heading = "Output")]
        report: Option<PathBuf>,
    },
}

/// The configuration of a command: the file (given, or `dbgen.yaml` if present) under the
/// flags.
fn resolve(target: Target, rows: Option<Rows>) -> Result<Config> {
    let mut o =
        Overrides { database: target.database, dialect: target.dialect.map(|d| d.name().to_string()), schema: target.schema, ..Overrides::default() };
    if let Some(r) = rows {
        o.rows = r.rows;
        o.set("default_rows", r.default_rows);
    }
    let default = Path::new("dbgen.yaml");
    let file = target.config.or_else(|| default.exists().then(|| default.to_path_buf()));
    Config::resolve(file.as_deref(), &o)
}

/// Runs the command; `Ok` holds the exit code of a command that reported its own failure.
fn run(command: Command) -> Result<u8> {
    match command {
        Command::Inspect { target, rows, json, output } => run::inspect(&resolve(target, Some(rows))?, json, output.as_deref())?,
        Command::Init { target, default_rows, output } => run::init(&resolve(target, None)?, default_rows, output.as_deref())?,
        Command::Validate { target, rows } => run::validate(resolve(target, Some(rows))?)?,
        Command::Generate { target, rows, create_database, fresh, verify, report } => {
            let config = resolve(target, Some(rows))?;
            if create_database {
                run::create_database(&config)?;
            }
            let opts = GenerateOptions { config_path: config.path.clone(), reset: fresh, dry_run: false, report, progress_bars: true, verify };
            if let Some(e) = run::generate_config(config, &opts)?.error {
                return Err(e);
            }
        }
        Command::Verify { target, rows, report } => {
            // The results are the report: the failure gets its exit code, without a log line.
            if let Some(e) = run::verify_only(&resolve(target, Some(rows))?, report.as_deref())? {
                return Ok(e.exit_code());
            }
        }
    }
    Ok(0)
}

fn init_logging(level: &str) {
    let filter = EnvFilter::try_new(level).unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(|| LogWriter).with_target(false).init();
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    init_logging(&cli.log_level);
    let code = run(cli.command).unwrap_or_else(|e| {
        tracing::error!("{e}");
        e.exit_code()
    });
    ExitCode::from(code)
}
