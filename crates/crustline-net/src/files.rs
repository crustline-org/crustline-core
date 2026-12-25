//! How many files the system lets this program open. A connection is one, too.

/// Raises the limit as far as the system permits, because many systems start
/// programs with room for only 1024 files. Returns how many connections one
/// server may have, so that there are files left for the rest of the program.
pub(crate) fn allow_many() -> usize {
    raise().map_or(usize::MAX, |files| (files / 3).max(1))
}

/// `None` if there is no limit.
#[cfg(unix)]
fn raise() -> Option<usize> {
    use rustix::process::{Resource, getrlimit, setrlimit};

    let mut limit = getrlimit(Resource::Nofile);
    if limit.current != limit.maximum {
        let before = limit.current;
        limit.current = limit.maximum;
        // Refused by systems with another limit for the whole machine.
        if setrlimit(Resource::Nofile, limit).is_err() {
            limit.current = before;
        }
    }
    limit
        .current
        .map(|files| files.try_into().unwrap_or(usize::MAX))
}

#[cfg(not(unix))]
fn raise() -> Option<usize> {
    None
}
