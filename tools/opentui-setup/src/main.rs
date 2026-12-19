use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};
use ode_opentui_setup::{VERSION, detect_target, download_and_install, install, installed, target};

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("OpenTUI setup failed: {error:#}");
            std::process::ExitCode::FAILURE
        },
    }
}
fn run() -> Result<()> {
    let mut arguments = std::env::args_os().skip(1);
    let (mut selected, mut archive, mut force) = (None, None, false);
    let (mut audio_native, mut verify_only) = (false, false);
    let mut audio_helper = false;
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--help" | "-h") => {
                println!(
                    "Install verified OpenTUI {VERSION} native artifacts.\nUsage: cargo run -p ode-opentui-setup --locked -- [--target TARGET] [--archive ZIP] [--force]\n       cargo run -p ode-opentui-setup --locked -- --audio-native [--target TARGET] [--verify] [--force]\n       cargo run -p ode-opentui-setup --locked -- --audio-helper [--target TARGET] [--verify] [--force]\nOPENTUI_LIB_DIR overrides the default workspace/.opentui/native directory."
                );
                return Ok(());
            },
            Some("--target") => {
                selected = Some(
                    target(
                        arguments
                            .next()
                            .context("Missing target")?
                            .to_str()
                            .context("Non-UTF8 target")?,
                    )?
                    .to_owned(),
                )
            },
            Some("--archive") => {
                archive = Some(std::path::absolute(PathBuf::from(
                    arguments.next().context("Missing archive")?,
                ))?)
            },
            Some("--force") => force = true,
            Some("--audio-native") => audio_native = true,
            Some("--audio-helper") => audio_helper = true,
            Some("--verify") => verify_only = true,
            _ => bail!("Unknown argument; use --help"),
        }
    }
    let platform = selected.map_or_else(detect_target, Ok)?;
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|path| path.parent())
        .context("No workspace directory")?
        .to_path_buf();
    ensure!(!(audio_native && audio_helper), "Select --audio-native or --audio-helper");
    if audio_helper {
        ensure!(archive.is_none(), "--archive is for pinned OpenTUI releases");
        ode_opentui_setup::helper::prepare(&workspace, &platform, force, verify_only)?;
        return Ok(());
    }
    if audio_native {
        ensure!(
            archive.is_none(),
            "--archive is for pinned OpenTUI releases; audio builds pinned source"
        );
        ode_opentui_setup::audio::prepare(&workspace, &platform, force, verify_only)?;
        return Ok(());
    }
    ensure!(!verify_only, "--verify requires --audio-native or --audio-helper");
    let directory = match std::env::var_os("OPENTUI_LIB_DIR") {
        Some(value) => {
            ensure!(!value.is_empty(), "OPENTUI_LIB_DIR must not be empty");
            PathBuf::from(value)
        },
        None => workspace.join(".opentui/native"),
    };
    let destination = std::path::absolute(directory)?;
    if !force && installed(&destination, &platform) {
        println!("OpenTUI {VERSION} ({platform}) is ready at {}", destination.display());
        return Ok(());
    }
    match archive {
        Some(archive) => install(&archive, &destination, &platform)?,
        None => download_and_install(&destination, &platform)?,
    };
    println!("Installed OpenTUI {VERSION} ({platform}) at {}", destination.display());
    Ok(())
}
