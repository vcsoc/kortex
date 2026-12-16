/// Resource limits applied to every extraction.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Maximum accepted input size in bytes.
    pub max_input_bytes: u64,
    /// Maximum output size in bytes; longer output is truncated with a marker.
    pub max_output_bytes: usize,
    /// Maximum total decompressed bytes read from a ZIP container.
    pub max_uncompressed_bytes: u64,
    /// Maximum number of ZIP entries.
    pub max_entries: usize,
    /// Maximum number of PDF pages extracted.
    pub max_pages: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: 32 * 1024 * 1024,
            max_output_bytes: 4 * 1024 * 1024,
            max_uncompressed_bytes: 64 * 1024 * 1024,
            max_entries: 2000,
            max_pages: 2000,
        }
    }
}
