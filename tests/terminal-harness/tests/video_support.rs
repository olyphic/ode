use anyhow::Result;

#[path = "support/account_flow.rs"]
pub mod account_flow;
#[path = "support/video_flow.rs"]
pub mod video_flow;

#[test]
fn failed_encoder_is_observable_silent_and_requires_no_interpreter() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ode-encoder-fail"))
        .current_dir(fixture.path())
        .args(["-i", "synthetic.mov", "synthetic.png"])
        .output()?;
    assert_eq!(output.status.code(), Some(127));
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    assert_eq!(std::fs::read(fixture.path().join("encoder-failure-invoked"))?, b"invoked");
    assert!(!fixture.path().join("synthetic.png").exists());
    Ok(())
}
