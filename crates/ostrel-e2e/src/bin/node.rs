//! The node the end-to-end tests start: the gateway binary's own entry point, built beside the tests so that
//! they find it without a build step of their own.

fn main() -> std::process::ExitCode {
    ostrel::entry::start()
}
