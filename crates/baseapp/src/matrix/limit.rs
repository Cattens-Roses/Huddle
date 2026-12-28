//! The largest upload allowed: the server's limit, or a lower one chosen in settings.
use std::sync::atomic::{AtomicUsize, Ordering};

/// Used until the server answers, and if it can't.
const DEFAULT: usize = 20 * 1024 * 1024;

static LIMIT: AtomicUsize = AtomicUsize::new(DEFAULT);
static CAP: AtomicUsize = AtomicUsize::new(usize::MAX);

pub(super) fn get() -> usize {
    LIMIT
        .load(Ordering::Relaxed)
        .min(CAP.load(Ordering::Relaxed))
}

/// The user's own limit in MB, where 0 leaves it to the server.
pub(super) fn set_cap(megabytes: u32) {
    let bytes = match megabytes {
        0 => usize::MAX,
        _ => (megabytes as usize).saturating_mul(0x10_0000),
    };
    CAP.store(bytes, Ordering::Relaxed);
}

/// `None` goes back to the default, for a newly opened account.
pub(super) fn set(bytes: Option<u64>) {
    let bytes = bytes.map_or(DEFAULT, |bytes| {
        usize::try_from(bytes).unwrap_or(usize::MAX)
    });
    LIMIT.store(bytes, Ordering::Relaxed);
}

/// The limit as people read it, rounded down so it is never overstated.
pub(super) fn label() -> String {
    format(get())
}

fn format(bytes: usize) -> String {
    match bytes {
        0..0x10_0000 => format!("{} KB", bytes / 1024),
        _ => format!("{} MB", bytes / 0x10_0000),
    }
}

/// `what` names the thing to choose instead, such as "one" or "an icon".
pub(super) fn too_large(what: &str) -> String {
    format!("That file is too large. Choose {what} under {}.", label())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_limits_without_rounding_up() {
        assert_eq!(format(DEFAULT), "20 MB");
        assert_eq!(format(50 * 1024 * 1024 - 1), "49 MB");
        assert_eq!(format(512 * 1024), "512 KB");
    }
}
