fn main() -> std::process::ExitCode {
    match ode_test_driver::vendor_sdk::entry() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("FAIL: SDK patch verification: {error:#}");
            std::process::ExitCode::FAILURE
        },
    }
}
