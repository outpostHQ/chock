//! A place in a file, as `FILE:FIRST-LAST` names it.

/// Some lines of a file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Lines {
    pub(crate) file: String,
    pub(crate) first: u32,
    pub(crate) last: u32,
}

impl Lines {
    /// Reads `FILE:A-B`, or `FILE:A` for one line.
    ///
    /// # Errors
    ///
    /// When the word is not in that form.
    pub(crate) fn of(said: &str) -> Result<Self, String> {
        let read = |said: &str| {
            let (file, lines) = said.rsplit_once(':')?;
            let (first, last) = lines.split_once('-').unwrap_or((lines, lines));
            let (first, last) = (first.parse().ok()?, last.parse().ok()?);
            (first > 0 && first <= last && !file.is_empty()).then(|| Self {
                file: file.replace('\\', "/"),
                first,
                last,
            })
        };
        read(said).ok_or_else(|| format!("`{said}` is not a place; write FILE:FIRST-LAST"))
    }
}
