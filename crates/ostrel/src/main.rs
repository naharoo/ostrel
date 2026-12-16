// musl's own allocator serialises concurrent allocations on one lock; the release binary is a musl build.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> std::process::ExitCode {
    ostrel::entry::start()
}
