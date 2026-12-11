//! Consistent operator interface for maintained vendored dependencies.
fn main() -> std::process::ExitCode {
    ode_test_driver::process::install_interrupt_handlers();
    match ode_test_driver::vendor_tool::entry() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("FAIL: vendor workflow: {error:#}");
            std::process::ExitCode::FAILURE
        },
    }
}
