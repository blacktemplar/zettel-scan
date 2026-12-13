//! Running the core's flows: files (relative paths: to the working directory), HTTP, blobs.

use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
    time::Duration,
};

use reqwest::blocking::Client;
use zettel_scan_core::{
    flow::{BlobRef, Flow, IoOp, IoResult},
    http::HttpResponse,
};

use crate::{Error, http};

/// How long a backend's server may take to answer.
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(60);

/// Performs the flows' operations. Clones share their HTTP connections.
#[derive(Clone)]
pub struct Io {
    blobs: HashMap<BlobRef, Vec<u8>>,
    client: Client,
}

impl Io {
    /// Performs operations with no blobs, waiting [`HTTP_TIMEOUT`] for each response.
    ///
    /// # Errors
    ///
    /// If the HTTP client cannot be built.
    pub fn new() -> Result<Self, Error> {
        Ok(Io {
            blobs: HashMap::new(),
            client: Client::builder()
                .timeout(HTTP_TIMEOUT)
                .build()
                .map_err(|source| Error::Http {
                    context: "creating the HTTP client".to_owned(),
                    source,
                })?,
        })
    }

    /// This with `bytes` as the blob `blob`, replacing what it was.
    #[must_use]
    pub fn with_blob(mut self, blob: BlobRef, bytes: Vec<u8>) -> Self {
        self.blobs.insert(blob, bytes);
        self
    }

    /// Runs `flow` to its end.
    ///
    /// # Errors
    ///
    /// The flow's failure.
    pub fn run<T: 'static>(&self, flow: Flow<T>) -> Result<T, Error> {
        Ok(flow.run(|op| self.perform(op))?)
    }

    /// Performs `op`; a failure is [`IoResult::Failed`].
    pub fn perform(&self, op: IoOp) -> IoResult {
        match self.try_perform(op) {
            Ok(result) => result,
            Err(error) => IoResult::Failed(error.to_string()),
        }
    }

    fn try_perform(&self, op: IoOp) -> Result<IoResult, Error> {
        let file_error = |context: String| move |source| Error::Io { context, source };
        match op {
            IoOp::ReadFile { path } => match fs::read(&path) {
                Ok(contents) => Ok(IoResult::FileContents(contents)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(IoResult::FileMissing),
                Err(error) => Err(file_error(format!("reading {path}"))(error)),
            },
            IoOp::AppendFile { path, data } => {
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .and_then(|mut file| file.write_all(&data))
                    .map_err(file_error(format!("appending to {path}")))?;
                Ok(IoResult::FileWritten)
            }
            IoOp::WriteBlob { path, blob } => {
                let Some(bytes) = self.blobs.get(&blob) else {
                    return Err(Error::NoBlob(blob.0));
                };
                if let Some(dir) = Path::new(&path).parent() {
                    fs::create_dir_all(dir)
                        .map_err(file_error(format!("creating {}", dir.display())))?;
                }
                fs::write(&path, bytes).map_err(file_error(format!("writing {path}")))?;
                Ok(IoResult::FileWritten)
            }
            IoOp::Http(request) => {
                let context = |what: &str| format!("{what} {}", request.url);
                let response =
                    http::build(&self.client, &request, |blob| self.blobs.get(blob).cloned())?
                        .send()
                        .map_err(|source| Error::Http {
                            context: context("sending a request to"),
                            source,
                        })?;
                let status = response.status().as_u16();
                let body = response.bytes().map_err(|source| Error::Http {
                    context: context("reading the response of"),
                    source,
                })?;
                Ok(IoResult::Http(HttpResponse {
                    status,
                    body: body.to_vec(),
                }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use zettel_scan_core::flow;

    use super::*;

    #[test]
    fn appends_and_reads_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log").to_string_lossy().into_owned();
        let io = Io::new().unwrap();

        io.run(flow::append_file(path.clone(), b"a".to_vec()))
            .unwrap();
        io.run(flow::append_file(path.clone(), b"b".to_vec()))
            .unwrap();

        assert_eq!(io.run(flow::read_file(path)).unwrap(), Some(b"ab".to_vec()));
        let missing = dir.path().join("missing").to_string_lossy().into_owned();
        assert_eq!(io.run(flow::read_file(missing)).unwrap(), None);
    }

    #[test]
    fn writes_a_blob_into_a_new_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photos/1.jpg");
        let io = Io::new()
            .unwrap()
            .with_blob(BlobRef("photo".to_owned()), b"jpeg".to_vec());

        io.run(flow::write_blob(
            path.to_string_lossy().into_owned(),
            BlobRef("photo".to_owned()),
        ))
        .unwrap();

        assert_eq!(fs::read(path).unwrap(), b"jpeg");
    }

    #[test]
    fn fails_on_a_blob_it_does_not_have() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("1.jpg").to_string_lossy().into_owned();

        let result = Io::new()
            .unwrap()
            .run(flow::write_blob(path, BlobRef("photo".to_owned())));

        assert!(result.is_err());
    }
}
