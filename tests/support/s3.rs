//! An in-process, path-style S3 mock for backup tests.
//!
//! Serves only the operations the backup code uses: a `ListObjectsV2` listing on
//! `GET /{bucket}/` and object writes on `PUT /{bucket}/{key}`. Authorization headers are
//! ignored. Any DELETE increments a counter and fails the test when the mock is dropped.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::{
    body::Bytes,
    extract::{OriginalUri, Query, State},
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
    Router,
};
use chrono::{DateTime, SecondsFormat, Utc};

struct StoredObject {
    bytes: Vec<u8>,
    last_modified: String,
}

#[derive(Default)]
struct Inner {
    objects: HashMap<String, StoredObject>,
    puts: Vec<String>,
    deletes: u64,
}

struct MockState {
    bucket: String,
    inner: Arc<Mutex<Inner>>,
}

/// A running S3 mock bound to a free localhost port.
pub struct MockS3 {
    endpoint: String,
    bucket: String,
    inner: Arc<Mutex<Inner>>,
    handle: tokio::task::JoinHandle<()>,
}

impl MockS3 {
    /// Starts the mock on `127.0.0.1:0` with bucket `test-bucket`.
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the mock S3 listener should bind");
        let addr = listener
            .local_addr()
            .expect("the mock S3 listener should have an address");
        let bucket = "test-bucket".to_string();
        let inner = Arc::new(Mutex::new(Inner::default()));
        let state = Arc::new(MockState {
            bucket: bucket.clone(),
            inner: Arc::clone(&inner),
        });
        let app = Router::new()
            .route("/{*path}", any(dispatch))
            .with_state(state);
        let handle = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("the mock S3 server should run");
        });

        Self {
            endpoint: format!("http://{addr}"),
            bucket,
            inner,
            handle,
        }
    }

    /// The `http://host:port` endpoint the bucket client should be configured with.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// The bucket name the mock serves.
    #[must_use]
    pub fn bucket(&self) -> &str {
        &self.bucket
    }

    /// Seeds an object with the given `LastModified` timestamp.
    pub fn seed(&self, key: &str, last_modified: &str) {
        self.seed_with_bytes(key, b"remote", last_modified);
    }

    /// Seeds an object with chosen bytes and `LastModified` timestamp.
    pub fn seed_with_bytes(&self, key: &str, bytes: &[u8], last_modified: &str) {
        self.lock().objects.insert(
            key.to_string(),
            StoredObject {
                bytes: bytes.to_vec(),
                last_modified: last_modified.to_string(),
            },
        );
    }

    /// Seeds an object whose `LastModified` is `last_modified`, formatted as RFC 3339.
    pub fn seed_at(&self, key: &str, last_modified: DateTime<Utc>) {
        self.seed(
            key,
            &last_modified.to_rfc3339_opts(SecondsFormat::Secs, true),
        );
    }

    /// The keys PUT to the mock, in order.
    #[must_use]
    pub fn puts(&self) -> Vec<String> {
        self.lock().puts.clone()
    }

    /// How many DELETE requests reached the mock.
    #[must_use]
    pub fn deletes(&self) -> u64 {
        self.lock().deletes
    }

    /// The stored bytes for `key`, if it exists.
    #[must_use]
    pub fn object(&self, key: &str) -> Option<Vec<u8>> {
        self.lock()
            .objects
            .get(key)
            .map(|object| object.bytes.clone())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("the mock S3 state lock")
    }
}

impl Drop for MockS3 {
    fn drop(&mut self) {
        self.handle.abort();
        let deletes = self.inner.lock().map_or(0, |inner| inner.deletes);
        if deletes > 0 && !std::thread::panicking() {
            panic!("the backup code sent {deletes} DELETE request(s) to the mock bucket");
        }
    }
}

async fn dispatch(
    State(state): State<Arc<MockState>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let path = uri.path().trim_start_matches('/');
    let (bucket, key) = path
        .split_once('/')
        .map_or((path, ""), |(bucket, key)| (bucket, key));

    match method {
        Method::GET => list_response(&state, bucket, &query),
        Method::PUT => put_response(&state, bucket, key, &body),
        Method::DELETE => {
            state.inner.lock().expect("the mock S3 state lock").deletes += 1;
            StatusCode::METHOD_NOT_ALLOWED.into_response()
        }
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

fn list_response(state: &MockState, bucket: &str, query: &HashMap<String, String>) -> Response {
    if bucket != state.bucket {
        return StatusCode::NOT_FOUND.into_response();
    }
    let prefix = query.get("prefix").map(String::as_str).unwrap_or_default();
    let inner = state.inner.lock().expect("the mock S3 state lock");

    let mut contents = String::new();
    for (key, object) in &inner.objects {
        if !key.starts_with(prefix) {
            continue;
        }
        contents.push_str(&format!(
            "<Contents><Key>{}</Key><LastModified>{}</LastModified><ETag>\"mock-etag\"</ETag><Size>{}</Size><StorageClass>STANDARD</StorageClass></Contents>",
            escape_xml(key),
            escape_xml(&object.last_modified),
            object.bytes.len()
        ));
    }
    let xml = format!(
        "<ListBucketResult><Name>{}</Name><Prefix>{}</Prefix><MaxKeys>1000</MaxKeys><IsTruncated>false</IsTruncated>{contents}</ListBucketResult>",
        escape_xml(&state.bucket),
        escape_xml(prefix)
    );

    let mut response = xml.into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/xml"),
    );
    response
}

fn put_response(state: &MockState, bucket: &str, key: &str, body: &Bytes) -> Response {
    if bucket != state.bucket {
        return StatusCode::NOT_FOUND.into_response();
    }
    if key.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }

    let mut inner = state.inner.lock().expect("the mock S3 state lock");
    inner.puts.push(key.to_string());
    inner.objects.insert(
        key.to_string(),
        StoredObject {
            bytes: body.to_vec(),
            last_modified: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        },
    );
    drop(inner);

    let mut response = StatusCode::OK.into_response();
    response
        .headers_mut()
        .insert(header::ETAG, HeaderValue::from_static("\"mock-etag\""));
    response
}

fn escape_xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
