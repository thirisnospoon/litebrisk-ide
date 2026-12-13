//! With `LITEBRISK_IDE_LOG=<level>` (error, warn, info, debug, trace), messages of GPUI and the
//! other crates that use `log` go to stderr: for finding out why a window stays empty or a
//! GPU is refused, mostly on Linux. Without it nothing is logged.

struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::max_level()
    }

    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("[{} {}] {}", r.level(), r.target(), r.args());
        }
    }

    fn flush(&self) {}
}

pub fn install() {
    let Some(level) = std::env::var("LITEBRISK_IDE_LOG").ok().and_then(|l| l.parse::<log::LevelFilter>().ok()) else { return };
    if log::set_logger(&Stderr).is_ok() {
        log::set_max_level(level);
    }
}
