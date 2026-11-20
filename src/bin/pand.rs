//! pand — the Pan daemon.
//!
//!   pand          run in the foreground; refuses if a pand is already up
//!   pand restart  kill EVERY pand on this machine, then run in the foreground
//!   pand start    the same as restart, kept because fingers remember it
//!   pand stop     kill EVERY pand on this machine and exit
//!   pand status   say whether one is running, and what it has been doing
//!   pand move-addresses <store-id>
//!                 with no pand running: rewrite one store's addresses to
//!                 begin with the squad and user its soul's .lex/repo.yml
//!                 names. The store as it was is kept beside the new one.
//!
//! There is no launchd job any more (Rob removed it, 2026-09-04): a terminal
//! starts pand and owns it. `stop` still boots out the old label in case a
//! plist ever comes back.
//!
//! No flags. Everything else is in `~/.config/pan/config.yml` (stores,
//! default, port, model endpoints); a missing file means one store at `~/.pan`
//! and no model stages.
//!
//! "Every pand" means: the launchd job `ai.repolex.pand` is booted out so it
//! cannot respawn, then every process named pand (other than this one) gets
//! SIGTERM, then SIGKILL if it is still there five seconds later. Rob,
//! 2026-09-04: two pands alive at once, one under launchd and one in a
//! terminal, cost a morning; start and stop must leave exactly one or zero.

use anyhow::Result;
use std::sync::Arc;

const LAUNCHD_LABEL: &str = "ai.repolex.pand";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => {
            refuse_if_already_running();
            serve()
        }
        ["restart"] | ["start"] => {
            stop_all();
            serve()
        }
        ["stop"] => {
            stop_all();
            Ok(())
        }
        ["status"] => status(),
        ["check-config"] => check_config(None),
        ["check-config", file] => check_config(Some(file)),
        ["move-addresses", store] => move_addresses(store),
        _ => {
            eprintln!(
                "usage: pand | pand restart | pand stop | pand status | pand check-config [file] | pand move-addresses <store-id>\n  (no flags; configure in {})",
                pan::daemon::config::config_dir()
                    .join("config.yml")
                    .display()
            );
            std::process::exit(2);
        }
    }
}

/// Every pand process on this machine except this one.
fn other_pands() -> Vec<u32> {
    let me = std::process::id();
    std::process::Command::new("pgrep")
        .args(["-x", "pand"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| l.trim().parse::<u32>().ok())
                .filter(|p| *p != me)
                .collect()
        })
        .unwrap_or_default()
}

/// Say so and stop, rather than letting the store layer fail on a lock file
/// somebody has to recognise (goodlux, 2026-09-21). Two pands cannot share a
/// store: the first one to open it holds the lock until it exits, so the
/// second gets "Resource temporarily unavailable" on a path deep inside a
/// repository, which says nothing about the actual problem.
fn refuse_if_already_running() {
    let pids = other_pands();
    if pids.is_empty() {
        return;
    }
    let who = pids
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    eprintln!("pand is already running (pid {who}).");
    if let Some((version, up)) = running_version_and_uptime() {
        eprintln!("  it is answering, version {version}, up {up}.");
    } else {
        eprintln!("  it is not answering on its port, so it may be wedged.");
    }
    eprintln!("  pand restart   stop it and run this build here");
    eprintln!("  pand stop      stop it and leave nothing running");
    eprintln!("  pand status    what it is doing right now");
    std::process::exit(1);
}

/// The running daemon's version and how long it has been up, when it answers.
fn running_version_and_uptime() -> Option<(String, String)> {
    let cfg = pan::daemon::config::DaemonConfig::load().ok()?;
    let h: serde_json::Value = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(2))
        .build()
        .ok()?
        .get(format!("{}/health", cfg.base_url()))
        .send()
        .ok()?
        .json()
        .ok()?;
    let secs = h["uptime_secs"].as_u64().unwrap_or(0);
    Some((
        h["version"].as_str().unwrap_or("?").to_string(),
        format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60),
    ))
}

fn serve() -> Result<()> {
    use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

    // Every line goes two places: the terminal that started pand, and
    // ~/.pan/logs/pand.log (appended across starts) — the file launchd used to
    // fill, kept now that a terminal owns the process (Rob, 2026-09-04).
    let log_dir = pan::daemon::config::default_store_dir().join("logs");
    std::fs::create_dir_all(&log_dir)?;
    let log_path = log_dir.join("pand.log");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,tower_http=info".into());
    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_writer(std::io::stderr))
        .with(
            fmt::layer()
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(file)),
        )
        .init();
    tracing::info!(log = %log_path.display(), "pand logging here as well as to this terminal");

    let cfg = pan::daemon::config::DaemonConfig::load()?;
    tracing::info!(config = %cfg.path.display(), stores = cfg.stores.len(), stages = cfg.models.len(), "pand starting");
    let daemon = Arc::new(pan::daemon::Daemon::open(cfg)?);
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(pan::daemon::http::serve(daemon))
}

/// Is pand running, and is it making model calls? Plain words, exit 0 when it
/// is running and answering, 1 otherwise — so a script can ask too.
fn status() -> Result<()> {
    let cfg = pan::daemon::config::DaemonConfig::load()?;
    let url = format!("{}/health", cfg.base_url());
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .build()?;
    let pids: Vec<String> = other_pands().iter().map(|p| p.to_string()).collect();
    match client
        .get(&url)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json::<serde_json::Value>())
    {
        Ok(h) => {
            let up = h["uptime_secs"].as_u64().unwrap_or(0);
            let stages: Vec<String> = h["stages"]
                .as_object()
                .map(|m| {
                    m.iter()
                        .map(|(k, v)| format!("{k}: {}", v.as_str().unwrap_or("?")))
                        .collect()
                })
                .unwrap_or_default();
            println!(
                "pand is RUNNING — pid {}, up {}h {:02}m {:02}s, version {}",
                h["pid"].as_u64().unwrap_or(0),
                up / 3600,
                (up % 3600) / 60,
                up % 60,
                h["version"].as_str().unwrap_or("?")
            );
            println!(
                "  serving {} for {} store(s), default {}",
                cfg.base_url(),
                h["stores"].as_array().map(|a| a.len()).unwrap_or(0),
                h["default"].as_str().unwrap_or("?")
            );
            println!(
                "  since start: {} image(s) stored, {} model call(s) made",
                h["images_stored"].as_u64().unwrap_or(0),
                h["model_calls"].as_u64().unwrap_or(0)
            );
            if let Some(rows) = h["counts"].as_array() {
                println!(
                    "  {:<8} {:>7} {:>7} {:>8} {:>7} {:>6} {:>7}",
                    "store", "images", "thumbs", "captions", "embeds", "poses", "regions"
                );
                for r in rows {
                    let g = |k: &str| r[k].as_u64().unwrap_or(0);
                    println!(
                        "  {:<8} {:>7} {:>7} {:>8} {:>7} {:>6} {:>7}",
                        r["store"]
                            .as_str()
                            .unwrap_or("?")
                            .chars()
                            .take(6)
                            .collect::<String>(),
                        g("images"),
                        g("thumbnails"),
                        g("captions"),
                        g("embeddings"),
                        g("poses"),
                        g("regions")
                    );
                }
            }
            if stages.is_empty() {
                println!("  model stages: none configured (ingest only)");
            } else {
                println!("  model stages: {}", stages.join("; "));
            }
            println!(
                "  log: {}",
                pan::daemon::config::default_store_dir()
                    .join("logs")
                    .join("pand.log")
                    .display()
            );
            if pids.len() > 1 {
                println!(
                    "  WARNING: {} pand processes exist ({}); `pand stop` kills them all",
                    pids.len(),
                    pids.join(", ")
                );
            }
            Ok(())
        }
        Err(_) if pids.is_empty() => {
            println!("pand is NOT running (nothing answers on {} and no pand process exists). Start it with: pand", cfg.base_url());
            std::process::exit(1);
        }
        Err(e) => {
            println!(
                "pand is NOT answering on {} but a pand process exists (pid {}): {e}\n  `pand stop` kills it; then `pand`",
                cfg.base_url(),
                pids.join(", ")
            );
            std::process::exit(1);
        }
    }
}

/// Kill every other pand on this machine. Prints what it did, in plain words.
fn stop_all() {
    use std::process::Command;

    // 1. The launchd job, so it cannot respawn what we are about to kill.
    let uid = unsafe { libc_getuid() };
    let target = format!("gui/{uid}/{LAUNCHD_LABEL}");
    let out = Command::new("launchctl")
        .args(["bootout", &target])
        .output();
    match out {
        Ok(o) if o.status.success() => {
            eprintln!("pand stop: launchd job {LAUNCHD_LABEL} booted out (it will not respawn)")
        }
        Ok(_) => eprintln!("pand stop: no launchd job {LAUNCHD_LABEL} was loaded"),
        Err(e) => eprintln!("pand stop: could not run launchctl: {e}"),
    }

    // 2. Every process named pand, except this one.
    let pids = other_pands;
    let first = pids();
    if first.is_empty() {
        eprintln!("pand stop: no other pand process was running");
        return;
    }
    for p in &first {
        let _ = Command::new("kill")
            .args(["-TERM", &p.to_string()])
            .status();
    }
    eprintln!("pand stop: sent SIGTERM to pand process(es) {:?}", first);
    for _ in 0..50 {
        if pids().is_empty() {
            eprintln!("pand stop: all pand processes have exited");
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let left = pids();
    for p in &left {
        let _ = Command::new("kill")
            .args(["-KILL", &p.to_string()])
            .status();
    }
    eprintln!("pand stop: {:?} did not exit in 5 s; sent SIGKILL", left);
    std::thread::sleep(std::time::Duration::from_millis(200));
    let still = pids();
    if still.is_empty() {
        eprintln!("pand stop: all pand processes have exited");
    } else {
        eprintln!(
            "pand stop: STILL RUNNING after SIGKILL: {:?} — check `ps -p {}`",
            still,
            still
                .iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
    }
}

extern "C" {
    #[link_name = "getuid"]
    fn libc_getuid() -> u32;
}

/// Run the start-time loader over a config file without starting anything,
/// so an editor can check a file before it replaces the live one (w3bl0rd,
/// 2026-10-08). Prompt names are looked up in the real prompts folder, so
/// a candidate written anywhere checks the same as the live file would.
/// Prints what passed and exits 0, or the loader's own message and exits 1.
fn check_config(file: Option<&str>) -> Result<()> {
    let dir = pan::daemon::config::config_dir();
    let path = match file {
        Some(f) => std::path::PathBuf::from(f),
        None => dir.join("config.yml"),
    };
    if !path.exists() {
        eprintln!("{}: no such file", path.display());
        std::process::exit(1);
    }
    match pan::daemon::config::DaemonConfig::load_from_with(
        &path,
        Some(&dir.join("prompts")),
        false,
    ) {
        Ok(cfg) => {
            let on: Vec<String> = cfg
                .active_models()
                .map(|(stage, ep)| format!("{stage} ({})", ep.model))
                .collect();
            println!(
                "ok: {} — {} store(s), port {}, passes on: {}",
                path.display(),
                cfg.stores.len(),
                cfg.port,
                if on.is_empty() {
                    "none".to_string()
                } else {
                    on.join(", ")
                }
            );
            Ok(())
        }
        Err(e) => {
            eprintln!("{e:#}");
            std::process::exit(1);
        }
    }
}

/// `pand move-addresses <store-id>`: move one store's addresses to the root
/// its soul's `.lex/repo.yml` declares. Runs only while no pand is up; the
/// store's lock is taken for the length of the move.
fn move_addresses(store_id: &str) -> Result<()> {
    refuse_if_already_running();
    let cfg = pan::daemon::config::DaemonConfig::load()?;
    let entries = pan::daemon::registry::resolve_all(&cfg.stores)?;
    let Some(entry) = entries.iter().find(|e| e.id == store_id) else {
        let known: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        anyhow::bail!("no store with the id {store_id}; the stores in the config are: {}", known.join(", "));
    };
    let layout = pan::layout::PanLayout::resolve(&entry.root, cfg.media_root_for(&entry.id).as_deref());
    let declared = pan::address::declared_at(&entry.root)?.addresses;
    let Some(stored) = pan::migrate::stored_root(&layout)? else {
        println!("{store_id}: nothing is stored yet; it will open under {}", declared.root());
        return Ok(());
    };
    if stored == declared.root() {
        println!("{store_id}: its addresses already begin with {stored}; nothing to move");
        return Ok(());
    }
    println!("{store_id} at {}: moving addresses from {stored} to {}", entry.root.display(), declared.root());
    let started = std::time::Instant::now();
    let r = pan::migrate::move_addresses(&layout, &stored, declared.root(), &|line| println!("  {line}"))?;
    println!(
        "{store_id}: moved in {:.0?}. {} statements ({} rewritten), {} files rewritten, {} files needed nothing. Kept: {}",
        started.elapsed(),
        r.statements,
        r.statements_changed,
        r.files_rewritten,
        r.files_unchanged,
        r.kept.display()
    );
    Ok(())
}
