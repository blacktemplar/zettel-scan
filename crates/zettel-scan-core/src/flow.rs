//! Sans-IO flows: a [`Flow`] asks its caller for one I/O operation at a time and continues with
//! the result, until it is done.

use std::fmt;

use crate::{
    backends::BookingId,
    http::{HttpRequest, HttpResponse},
};

/// An I/O operation for the caller to perform.
#[derive(Debug, Clone, PartialEq)]
pub enum IoOp {
    /// Read the whole file: [`IoResult::FileContents`], or [`IoResult::FileMissing`] if there is
    /// none.
    ReadFile { path: String },
    /// Append `data` to the file, creating it if missing: [`IoResult::FileWritten`].
    AppendFile { path: String, data: Vec<u8> },
    /// Write the blob to the file, replacing it if present: [`IoResult::FileWritten`].
    WriteBlob { path: String, blob: BlobRef },
    /// Send the request: [`IoResult::Http`] with the response, whatever its status.
    Http(HttpRequest),
}

/// The result of an [`IoOp`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IoResult {
    FileContents(Vec<u8>),
    FileMissing,
    FileWritten,
    Http(HttpResponse),
    /// The operation failed; the message says why.
    Failed(String),
}

/// The caller's handle of a JPEG image (such as a receipt's photo), so that the core need not
/// hold its bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BlobRef(pub String);

/// A computation of a `T` that needs I/O, at its current step.
#[must_use]
pub enum Flow<T> {
    /// Perform the operation and [resume](Next::resume) with its result.
    Io(IoOp, Next<T>),
    Done(T),
    Failed(FlowError),
}

/// The rest of a [`Flow`] after an [`IoOp`].
pub struct Next<T>(Box<dyn FnOnce(IoResult) -> Flow<T> + Send>);

impl<T> Next<T> {
    /// Continues the flow with the result of the operation it asked for.
    pub fn resume(self, result: IoResult) -> Flow<T> {
        (self.0)(result)
    }
}

impl<T: 'static> Flow<T> {
    /// Performs `op`, then continues with `then` of its result.
    pub fn io(op: IoOp, then: impl FnOnce(IoResult) -> Flow<T> + Send + 'static) -> Self {
        Flow::Io(op, Next(Box::new(then)))
    }

    /// `Done` or `Failed`, as `result` is.
    pub fn from_result(result: Result<T, FlowError>) -> Self {
        match result {
            Ok(value) => Flow::Done(value),
            Err(error) => Flow::Failed(error),
        }
    }

    /// Continues with `then` of this flow's output; a failure fails the whole.
    pub fn and_then<U: 'static>(self, then: impl FnOnce(T) -> Flow<U> + Send + 'static) -> Flow<U> {
        match self {
            Flow::Io(op, next) => Flow::io(op, move |result| next.resume(result).and_then(then)),
            Flow::Done(value) => then(value),
            Flow::Failed(error) => Flow::Failed(error),
        }
    }

    /// This flow with `f` applied to its failure.
    pub fn map_err(self, f: impl FnOnce(FlowError) -> FlowError + Send + 'static) -> Self {
        match self {
            Flow::Io(op, next) => Flow::io(op, move |result| next.resume(result).map_err(f)),
            Flow::Done(value) => Flow::Done(value),
            Flow::Failed(error) => Flow::Failed(f(error)),
        }
    }

    /// This flow with `f` applied to its output.
    pub fn map<U: 'static>(self, f: impl FnOnce(T) -> U + Send + 'static) -> Flow<U> {
        self.and_then(|value| Flow::Done(f(value)))
    }

    /// Runs the flow to its end, performing each operation with `perform`.
    ///
    /// # Errors
    ///
    /// The flow's failure.
    pub fn run(self, mut perform: impl FnMut(IoOp) -> IoResult) -> Result<T, FlowError> {
        let mut flow = self;
        loop {
            match flow {
                Flow::Io(op, next) => flow = next.resume(perform(op)),
                Flow::Done(value) => return Ok(value),
                Flow::Failed(error) => return Err(error),
            }
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Flow<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Flow::Io(op, _) => f.debug_tuple("Io").field(op).finish_non_exhaustive(),
            Flow::Done(value) => f.debug_tuple("Done").field(value).finish(),
            Flow::Failed(error) => f.debug_tuple("Failed").field(error).finish(),
        }
    }
}

/// Reads the file at `path`: its contents, `None` if there is none.
pub fn read_file(path: String) -> Flow<Option<Vec<u8>>> {
    Flow::io(IoOp::ReadFile { path }, |result| match result {
        IoResult::FileContents(contents) => Flow::Done(Some(contents)),
        IoResult::FileMissing => Flow::Done(None),
        other => Flow::Failed(FlowError::unexpected("ReadFile", other)),
    })
}

/// Appends `data` to the file at `path`.
pub fn append_file(path: String, data: Vec<u8>) -> Flow<()> {
    Flow::io(IoOp::AppendFile { path, data }, written("AppendFile"))
}

/// Writes `blob` to the file at `path`.
pub fn write_blob(path: String, blob: BlobRef) -> Flow<()> {
    Flow::io(IoOp::WriteBlob { path, blob }, written("WriteBlob"))
}

/// Sends `request`: its response, whatever the status.
pub fn http(request: HttpRequest) -> Flow<HttpResponse> {
    Flow::io(IoOp::Http(request), |result| match result {
        IoResult::Http(response) => Flow::Done(response),
        other => Flow::Failed(FlowError::unexpected("Http", other)),
    })
}

/// Runs `flows` one after the other: their outputs in order; the first failure fails it.
pub fn sequence<T: Send + 'static>(flows: Vec<Flow<T>>) -> Flow<Vec<T>> {
    fn rest<T: Send + 'static>(
        mut flows: std::vec::IntoIter<Flow<T>>,
        mut outputs: Vec<T>,
    ) -> Flow<Vec<T>> {
        match flows.next() {
            None => Flow::Done(outputs),
            Some(flow) => flow.and_then(move |output| {
                outputs.push(output);
                rest(flows, outputs)
            }),
        }
    }
    rest(flows.into_iter(), Vec::new())
}

fn written(op: &'static str) -> impl FnOnce(IoResult) -> Flow<()> + Send {
    move |result| match result {
        IoResult::FileWritten => Flow::Done(()),
        other => Flow::Failed(FlowError::unexpected(op, other)),
    }
}

/// Why a [`Flow`] failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowError {
    /// The caller could not perform an operation.
    Io(String),
    /// The caller answered an operation with a result of another kind.
    UnexpectedResult { op: &'static str, result: String },
    /// The backend cannot do this (see its capabilities).
    Unsupported,
    /// The backend's data cannot be read.
    Corrupt(String),
    /// No booking has this id.
    UnknownBooking(String),
    /// The backend refused a request; the message says why.
    Rejected { status: u16, message: String },
    /// The receipt was booked, but its photo could not be attached.
    NotAttached {
        booking: BookingId,
        error: Box<FlowError>,
    },
}

impl FlowError {
    fn unexpected(op: &'static str, result: IoResult) -> Self {
        match result {
            IoResult::Failed(message) => FlowError::Io(message),
            other => FlowError::UnexpectedResult {
                op,
                result: format!("{other:?}"),
            },
        }
    }
}

impl fmt::Display for FlowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlowError::Io(message) => f.write_str(message),
            FlowError::UnexpectedResult { op, result } => {
                write!(f, "{op} was answered with {result}")
            }
            FlowError::Unsupported => f.write_str("the backend does not support this"),
            FlowError::Corrupt(message) => write!(f, "the backend's data is corrupt: {message}"),
            FlowError::UnknownBooking(id) => write!(f, "no booking has the id {id:?}"),
            FlowError::Rejected { status, message } => {
                write!(f, "the backend refused the request ({status}): {message}")
            }
            FlowError::NotAttached { booking, error } => {
                write!(
                    f,
                    "booked as {booking}, but the photo was not attached: {error}"
                )
            }
        }
    }
}

impl std::error::Error for FlowError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::run_scripted;

    #[test]
    fn runs_a_sequence_in_order() {
        let flows = ["a", "b"]
            .into_iter()
            .map(|path| read_file(path.to_owned()).map(Option::unwrap_or_default))
            .collect();

        let (ops, outputs) = run_scripted(
            sequence(flows),
            [
                IoResult::FileContents(b"1".to_vec()),
                IoResult::FileContents(b"2".to_vec()),
            ],
        );

        assert_eq!(ops.len(), 2);
        assert_eq!(outputs, Ok(vec![b"1".to_vec(), b"2".to_vec()]));
    }

    #[test]
    fn continues_with_the_result_of_each_operation() {
        let flow = read_file("a".to_owned()).and_then(|contents| {
            let data = contents.unwrap_or_default();
            append_file("b".to_owned(), data).map(|()| "done")
        });

        let (ops, output) = run_scripted(
            flow,
            [IoResult::FileContents(b"x".to_vec()), IoResult::FileWritten],
        );

        assert_eq!(
            ops,
            [
                IoOp::ReadFile {
                    path: "a".to_owned()
                },
                IoOp::AppendFile {
                    path: "b".to_owned(),
                    data: b"x".to_vec()
                },
            ]
        );
        assert_eq!(output, Ok("done"));
    }

    #[test]
    fn reads_a_missing_file_as_none() {
        let (_, output) = run_scripted(read_file("a".to_owned()), [IoResult::FileMissing]);

        assert_eq!(output, Ok(None));
    }

    #[test]
    fn fails_with_the_callers_error() {
        let flow = append_file("a".to_owned(), Vec::new()).map(|()| "never");

        let (_, output) = run_scripted(flow, [IoResult::Failed("disk full".to_owned())]);

        assert_eq!(output, Err(FlowError::Io("disk full".to_owned())));
    }

    #[test]
    fn fails_on_a_result_of_another_kind() {
        let (_, output) = run_scripted(
            write_blob("a".to_owned(), BlobRef("photo".to_owned())),
            [IoResult::FileMissing],
        );

        assert!(matches!(
            output,
            Err(FlowError::UnexpectedResult {
                op: "WriteBlob",
                ..
            })
        ));
    }
}
