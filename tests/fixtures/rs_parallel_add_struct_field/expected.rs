/// Options for one merge.
#[derive(Debug, Default)]
pub struct Options {
    /// Conflict marker length.
    pub marker_size: usize,
    /// Largest file merged entity by entity.
    pub max_file_bytes: usize,
    /// Write a diff3 base section.
    pub diff3: bool,
    #[doc(hidden)]
    pub trace: Option<String>,
}

impl Options {
    pub fn new() -> Self {
        Self::default()
    }
}
