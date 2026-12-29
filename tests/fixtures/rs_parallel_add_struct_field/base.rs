/// Options for one merge.
#[derive(Debug, Default)]
pub struct Options {
    /// Conflict marker length.
    pub marker_size: usize,
    /// Largest file merged entity by entity.
    pub max_file_bytes: usize,
}

impl Options {
    pub fn new() -> Self {
        Self::default()
    }
}
