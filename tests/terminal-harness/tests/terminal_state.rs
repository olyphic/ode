//! Regression for the independent stdin/stdout descriptions used by real terminal hosts.
#[cfg(unix)]
#[test]
#[ignore = "requires ODE_TEST_BINARY; isolated demo/form sessions, no authentication"]
fn independent_stdio_flags_and_termios_are_restored_after_demo_and_signin() -> anyhow::Result<()> {
    use std::fs;
    use std::path::PathBuf;

    use ode_terminal_harness::{Fixture, SpawnOptions, Terminal};

    for (arguments, ready) in [
        (&["--demo"][..], "OFFLINE DEMO"),
        (&["--login"][..], "Matrix ID"),
    ] {
        let fixture = Fixture::new()?;
        let mut terminal = Terminal::spawn_with_options(
            &fixture,
            "independent-stdio-restoration",
            arguments,
            120,
            40,
            SpawnOptions {
                stdio_probe: Some(PathBuf::from(env!("CARGO_BIN_EXE_ode-stdio-probe"))),
                ..Default::default()
            },
        )?;
        terminal.wait_text(ready)?;
        terminal.quit_cleanly()?;
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(fixture.root().join("stdio-flags.json"))?)?;
        // Match the original Python contract: inspect blocking state on both retained
        // open descriptions. Other F_GETFL status bits vary across Unix tty drivers.
        let before: [i64; 2] = serde_json::from_value(report["before"].clone())?;
        let after: [i64; 2] = serde_json::from_value(report["after"].clone())?;
        for (before, after) in before.into_iter().zip(after) {
            let before = before & i64::from(libc::O_NONBLOCK);
            let after = after & i64::from(libc::O_NONBLOCK);
            terminal.require(
                before == 0 && after == before,
                &format!("ode changed inherited PTY blocking state: {report}"),
            )?;
        }
    }
    Ok(())
}
