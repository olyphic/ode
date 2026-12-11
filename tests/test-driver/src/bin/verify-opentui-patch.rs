fn main() -> std::process::ExitCode {
    match ode_test_driver::vendor_opentui::entry() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("FAIL: OpenTUI patch verification: {error:#}");
            std::process::ExitCode::FAILURE
        },
    }
}
