//! Interpreter-free lifecycle probe; all data belongs to this disposable fixture.
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

fn main() -> anyhow::Result<()> {
    let mut arguments = std::env::args_os().skip(1);
    let mode = arguments.next().ok_or_else(|| anyhow::anyhow!("Missing probe mode"))?;
    let marker =
        PathBuf::from(arguments.next().ok_or_else(|| anyhow::anyhow!("Missing probe marker"))?);
    let token = std::env::var("ODE_TUWUNEL_REGISTRATION_TOKEN")?;
    anyhow::ensure!(
        token.len() == 48 && token.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Invalid synthetic registration token"
    );
    anyhow::ensure!(
        std::env::var("ODE_TUWUNEL_SERVER_NAME")? == "tuwunel.test",
        "Invalid synthetic server name"
    );
    let url = std::env::var("ODE_TUWUNEL_URL")?;
    let port = url
        .strip_prefix("http://127.0.0.1:")
        .ok_or_else(|| anyhow::anyhow!("Non-loopback fixture"))?
        .parse::<u16>()?;
    anyhow::ensure!(port > 0, "Invalid loopback fixture port");
    let profile = PathBuf::from(
        std::env::var_os("ODE_TUWUNEL_PROFILE_ROOT")
            .ok_or_else(|| anyhow::anyhow!("No private profiles"))?,
    );
    anyhow::ensure!(profile.is_absolute() && profile.is_dir(), "Missing private fixture profiles");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        anyhow::ensure!(
            std::fs::metadata(&profile)?.permissions().mode() & 0o777 == 0o700,
            "Profiles are not private"
        );
        anyhow::ensure!(
            std::fs::metadata(profile.parent().unwrap().join("tuwunel.toml"))?
                .permissions()
                .mode() &
                0o777 ==
                0o600,
            "Configuration is not private"
        );
    }
    let artifacts = PathBuf::from(
        std::env::var_os("ODE_TUWUNEL_ARTIFACTS")
            .ok_or_else(|| anyhow::anyhow!("No fixture artifacts"))?,
    );
    anyhow::ensure!(artifacts.is_absolute() && artifacts.is_dir(), "Missing fixture artifacts");
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    println!("synthetic custom probe stdout; token={token}");
    eprintln!(
        "Bearer synthetic-tuwunel-probe-access-token {{\"password\":\"disposable-local-test-password-never-a-real-account\",\"access_token\":\"synthetic-tuwunel-probe-json-token\"}}"
    );
    std::io::stdout().flush()?;
    // Signal readiness only after stdout/stderr writes; the interrupt test cannot race them.
    // This private marker is outside published artifacts and stores only an owned path.
    options
        .open(marker)?
        .write_all(serde_json::to_vec(&serde_json::json!({"profile":profile}))?.as_slice())?;
    if mode == "failure" {
        std::process::exit(23);
    }
    anyhow::ensure!(mode == "hold", "Unknown probe mode");
    loop {
        std::thread::sleep(Duration::from_millis(20));
    }
}
