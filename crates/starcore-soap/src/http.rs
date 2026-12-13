//! The little HTTP/1.1 a SOAP endpoint needs: one request per connection (`Connection: close`, like gSOAP without
//! keep-alive), a body sized by `Content-Length`.

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Largest request head (request line and headers).
const MAX_HEAD: usize = 16 * 1024;
/// Largest request body: a command is a line of text.
pub(crate) const MAX_BODY: usize = 64 * 1024;

#[derive(Debug)]
pub(crate) struct Request {
    pub(crate) method: String,
    headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

impl Request {
    /// A header's value, name case ignored.
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Why a request could not be read; each maps to an HTTP status.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RequestError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("connection closed before a full request")]
    Closed,
    #[error("malformed request")]
    Malformed,
    #[error("request too large")]
    TooLarge,
    #[error("no Content-Length")]
    NoLength,
}

impl RequestError {
    /// The status to answer with; `None` when there is nobody to answer.
    pub(crate) fn status(&self) -> Option<Status> {
        match self {
            RequestError::Io(_) | RequestError::Closed => None,
            RequestError::Malformed => Some(Status::BadRequest),
            RequestError::TooLarge => Some(Status::PayloadTooLarge),
            RequestError::NoLength => Some(Status::LengthRequired),
        }
    }
}

pub(crate) async fn read_request<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S) -> Result<Request, RequestError> {
    let mut buffer = Vec::with_capacity(2048);
    let head_end = loop {
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
        if buffer.len() > MAX_HEAD {
            return Err(RequestError::TooLarge);
        }
        let mut chunk = [0u8; 2048];
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err(RequestError::Closed);
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = std::str::from_utf8(&buffer[..head_end]).map_err(|_| RequestError::Malformed)?;
    let mut lines = head.split("\r\n");
    let request_line = lines.next().ok_or(RequestError::Malformed)?;
    let mut parts = request_line.split(' ');
    let (Some(method), Some(_target), Some(version), None) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(RequestError::Malformed);
    };
    if !version.starts_with("HTTP/1.") || method.is_empty() {
        return Err(RequestError::Malformed);
    }
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(RequestError::Malformed)?;
        headers.push((name.trim().to_owned(), value.trim().to_owned()));
    }
    let mut request = Request { method: method.to_owned(), headers, body: Vec::new() };
    if request.method != "POST" {
        return Ok(request);
    }
    if request.header("Transfer-Encoding").is_some() {
        return Err(RequestError::NoLength);
    }
    let length: usize =
        request.header("Content-Length").ok_or(RequestError::NoLength)?.parse().map_err(|_| RequestError::Malformed)?;
    if length > MAX_BODY {
        return Err(RequestError::TooLarge);
    }
    if request.header("Expect").is_some_and(|e| e.eq_ignore_ascii_case("100-continue")) {
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await?;
    }
    let mut body = buffer.split_off(head_end + 4);
    if body.len() > length {
        return Err(RequestError::Malformed);
    }
    let missing = length - body.len();
    body.resize(length, 0);
    stream.read_exact(&mut body[length - missing..]).await.map_err(|error| match error.kind() {
        std::io::ErrorKind::UnexpectedEof => RequestError::Closed,
        _ => RequestError::Io(error),
    })?;
    request.body = body;
    Ok(request)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Ok,
    BadRequest,
    Unauthorized,
    Forbidden,
    MethodNotAllowed,
    LengthRequired,
    PayloadTooLarge,
    InternalServerError,
}

impl Status {
    pub(crate) fn line(self) -> &'static str {
        match self {
            Status::Ok => "200 OK",
            Status::BadRequest => "400 Bad Request",
            Status::Unauthorized => "401 Unauthorized",
            Status::Forbidden => "403 Forbidden",
            Status::MethodNotAllowed => "405 Method Not Allowed",
            Status::LengthRequired => "411 Length Required",
            Status::PayloadTooLarge => "413 Payload Too Large",
            Status::InternalServerError => "500 Internal Server Error",
        }
    }
}

/// An answer: a status and a SOAP envelope.
#[derive(Debug)]
pub(crate) struct Response {
    pub(crate) status: Status,
    pub(crate) body: String,
}

pub(crate) async fn write_response<S: AsyncWrite + Unpin>(stream: &mut S, response: &Response) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {}\r\nServer: StarCore/{}\r\nContent-Type: text/xml; charset=utf-8\r\nContent-Length: {}\r\n\
         Connection: close\r\n",
        response.status.line(),
        env!("CARGO_PKG_VERSION"),
        response.body.len()
    );
    match response.status {
        Status::Unauthorized => head.push_str("WWW-Authenticate: Basic realm=\"StarCore\", charset=\"UTF-8\"\r\n"),
        Status::MethodNotAllowed => head.push_str("Allow: POST\r\n"),
        _ => {}
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(response.body.as_bytes()).await?;
    stream.flush().await
}
