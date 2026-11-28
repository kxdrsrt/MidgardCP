mod api;
mod app;
mod asset_import;
mod asset_mirror;
mod assets;
mod btcpay;
mod cache;
mod commands;
mod discord;
mod gamedata;
mod html2md;
mod launcher;
mod mail;
mod mcp;
mod money;
mod nowpayments;
mod oauth;
mod paypal;
mod preview;
mod realm_data;
mod s3;
mod signup;
mod spa;
mod sso;
mod status;
mod stripe;
mod webauthn;
mod widgets;
mod woe;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "midgardcp",
    version,
    about = "MidgardCP – web control panel for rAthena"
)]
struct Cli {
    /// Configuration file (default: ./midgard.toml if it exists).
    #[arg(long, global = true, env = "MIDGARD_CONFIG")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the web server (migrates the database first unless disabled).
    Serve,
    /// Run pending database migrations and exit.
    Migrate,
    /// Print a new first-boot setup token (only while no administrator exists).
    SetupToken {
        /// Replace a token that is still valid.
        #[arg(long)]
        force: bool,
    },
    /// Check a realm's database: schema, capabilities, rights.
    Realm {
        #[command(subcommand)]
        command: RealmCommand,
    },
    /// Load a realm's rAthena YAML databases and report what was found.
    Yaml {
        #[command(subcommand)]
        command: YamlCommand,
    },
    /// Print the OpenAPI document of the web API (JSON).
    Openapi,
    /// MCP server for AI assistants on stdin/stdout (read-only unless --allow-write).
    Mcp {
        /// Offer the tools that change game data (ban, unban); each call still needs `confirm: true`.
        #[arg(long)]
        allow_write: bool,
    },
    /// Item icons and pictures from an extracted client folder.
    Assets {
        #[command(subcommand)]
        command: AssetsCommand,
    },
    /// Exit 0 if the local server answers /healthz (for container health checks).
    Healthcheck {
        #[arg(long, default_value = "http://127.0.0.1:8080/healthz")]
        url: String,
    },
}

#[derive(Subcommand)]
enum RealmCommand {
    Probe {
        realm: String,
        #[arg(long)]
        json: bool,
    },
    /// Fetch the realm's data (db/, conf/) from git now.
    Sync { realm: String },
}

#[derive(Subcommand)]
enum AssetsCommand {
    /// Import client pictures and item texts into `<server.data_dir>/assets` (replaces the last import).
    Import {
        /// Client folder with DATA.INI and its GRFs (read directly).
        #[arg(long, conflicts_with = "from", required_unless_present = "from")]
        client: Option<PathBuf>,
        /// Folder written by `assets pack` or scripts/extract-client-assets.sh (an unpacked upload ZIP).
        #[arg(long)]
        from: Option<PathBuf>,
        /// itemInfo files, highest priority first (e.g. System/iteminfo_import.lua, then System/itemInfo_kro.lub;
        /// with --client relative to the client folder). Default: with --client the only System/iteminfo* file,
        /// with --from the numbered files in `<from>/iteminfo/`.
        #[arg(long = "item-info")]
        item_info: Vec<String>,
        /// Code page of names and descriptions when they are not UTF-8 (kRO-based: euc-kr; bRO/iRO translations
        /// often windows-1252). Resource names are always euc-kr.
        #[arg(long, default_value = "euc-kr")]
        encoding: String,
    },
    /// Write the files the zrenderer sidecar needs for character pictures (its resources folder).
    RenderResources {
        /// Client folder with DATA.INI and its GRFs.
        #[arg(long)]
        client: PathBuf,
        /// zrenderer's resources folder (mounted as /zren/resources).
        #[arg(long)]
        out: PathBuf,
    },
    /// Write the upload ZIP for the staff page "Client assets" from a client folder (on the PC with the client).
    Pack {
        /// Client folder with DATA.INI and its GRFs.
        #[arg(long)]
        client: PathBuf,
        #[arg(long = "item-info")]
        item_info: Vec<String>,
        /// ZIP to write.
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Subcommand)]
enum YamlCommand {
    Check {
        /// Realm id from the configuration.
        realm: Option<String>,
        /// rAthena directory instead of a configured realm.
        #[arg(long, conflicts_with = "realm")]
        path: Option<PathBuf>,
        /// Override the detected mode.
        #[arg(long, value_parser = ["renewal", "pre-renewal"])]
        mode: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    init_tracing();
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = rt.block_on(async move {
        if let Command::Healthcheck { url } = &cli.command {
            return commands::healthcheck(url).await;
        }
        if let Command::Openapi = &cli.command {
            println!("{}", api::openapi_json());
            return Ok(ExitCode::SUCCESS);
        }
        if let Command::Yaml {
            command:
                YamlCommand::Check {
                    realm: None,
                    path,
                    mode,
                    json,
                },
        } = &cli.command
        {
            return commands::yaml_check(None, path.as_deref(), mode.as_deref(), *json);
        }
        if let Command::Assets {
            command:
                AssetsCommand::Pack {
                    client,
                    item_info,
                    out,
                },
        } = &cli.command
        {
            return commands::assets_pack(client, item_info, out);
        }
        if let Command::Assets {
            command: AssetsCommand::RenderResources { client, out },
        } = &cli.command
        {
            return commands::assets_render_resources(client, out);
        }
        let config = commands::load_config(cli.config.as_deref())?;
        match cli.command {
            Command::Serve => commands::serve(config).await,
            Command::Migrate => commands::migrate(&config).await,
            Command::Mcp { allow_write } => mcp::run(config, allow_write).await,
            Command::SetupToken { force } => commands::setup_token(&config, force).await,
            Command::Realm {
                command: RealmCommand::Probe { realm, json },
            } => commands::realm_probe(&config, &realm, json).await,
            Command::Realm {
                command: RealmCommand::Sync { realm },
            } => commands::realm_sync(&config, &realm).await,
            Command::Yaml {
                command:
                    YamlCommand::Check {
                        realm,
                        path,
                        mode,
                        json,
                    },
            } => {
                let realm = match realm.as_deref() {
                    Some(id) => Some(
                        config
                            .realm(id)
                            .ok_or_else(|| anyhow::anyhow!("unknown realm {id:?}"))?,
                    ),
                    None => None,
                };
                commands::yaml_check(realm, path.as_deref(), mode.as_deref(), json)
            }
            Command::Healthcheck { .. } | Command::Openapi => unreachable!(),
            Command::Assets {
                command:
                    AssetsCommand::Import {
                        client,
                        from,
                        item_info,
                        encoding,
                    },
            } => commands::assets_import(
                &config,
                client.as_deref(),
                from.as_deref(),
                &item_info,
                &encoding,
            ),
            Command::Assets {
                command: AssetsCommand::Pack { .. } | AssetsCommand::RenderResources { .. },
            } => unreachable!(),
        }
    });
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let filter =
        EnvFilter::try_from_env("MIDGARD_LOG").unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn"));
    let json = std::env::var("MIDGARD_LOG_FORMAT").is_ok_and(|v| v == "json");
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr);
    if json {
        builder.json().init();
    } else {
        builder.init();
    }
}
