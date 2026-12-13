use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum DataError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("{file}: {problem}")]
    Format { file: String, problem: String },
    #[error("table {table} has no column {column}")]
    MissingColumn { table: String, column: String },
    #[error("column {column} of table {table} is {actual:?}, not {expected:?}")]
    ColumnType { table: String, column: String, expected: crate::FieldType, actual: crate::FieldType },
}

impl DataError {
    pub(crate) fn format(file: &str, problem: impl Into<String>) -> Self {
        Self::Format { file: file.into(), problem: problem.into() }
    }
}
