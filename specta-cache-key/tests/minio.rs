//! Puts the generated VCL in front of a real S3 implementation, MinIO, and
//! checks that it never changes an answer: the status, the error code, the
//! headers a query can override, and the body.
//!
//! Set `SPECTA_MINIO` to a `minio` binary and `SPECTA_VINYL_TREE` to a built
//! `vinyl-cache` tree, with the AWS CLI on `PATH`. The test starts MinIO on a
//! free port with throwaway credentials, creates a bucket with one object
//! anyone may read, and presigns a URL for it. It then starts two vinyld
//! daemons in front of MinIO, one that only passes requests on and one that
//! calls the generated VCL first. For each URL it checks two things. MinIO
//! answers the URL the VCL should hand on the way it answers the original.
//! The two daemons answer alike, since vinyld has behavior of its own: it
//! fails a backend's 206 to a request without `Range`, which S3 sends for
//! `partNumber`. The AWS CLI runs with an empty environment and its own
//! config file, so no AWS profile or credential on the machine takes part.
//! Without the variables the test reports that it skipped.

#[path = "support/cases.rs"]
mod cases;

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use proptest::{
    strategy::{Strategy, ValueTree},
    test_runner::{Config, RngAlgorithm, TestRng, TestRunner},
};

use cases::{CASES, HOST};
use specta_cache_key::Dialect;

const SEED: [u8; 32] = *b"specta-vcl against MinIO, seed!!";
const SAMPLES: usize = 400;
const BUCKET: &str = "media";
const OBJECT: &str = "clip.mp4";
const BODY: &str = "specta-cache-key";
const ACCESS_KEY: &str = "specta-cache-key";
const SECRET_KEY: &str = "specta-cache-key-test-secret";

/// The response headers a GET's query can override.
const HEADERS: &[&str] = &[
    "content-type",
    "content-disposition",
    "content-encoding",
    "content-language",
    "cache-control",
    "expires",
];

/// A server this test started, stopped when the test ends.
struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A port nothing listens on yet.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .expect("a free port")
}

/// Starts `command`, logging to `log`, and waits until `ready` holds.
fn start(mut command: Command, port: u16, log: &Path, ready: impl Fn(u16) -> bool) -> Server {
    let file = File::create(log).expect("the log is created");
    let child = command
        .stdout(Stdio::from(
            file.try_clone().expect("the log handle clones"),
        ))
        .stderr(Stdio::from(file))
        .spawn()
        .expect("the server starts");
    let server = Server { child, port };
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ready(port) {
        assert!(
            Instant::now() < deadline,
            "the server did not come up; see {}",
            log.display()
        );
        thread::sleep(Duration::from_millis(200));
    }
    server
}

fn start_minio(minio: &Path, dir: &Path) -> Server {
    let port = free_port();
    let mut command = Command::new(minio);
    command
        .arg("server")
        .arg(dir.join("data"))
        .args(["--quiet", "--address"])
        .arg(format!("127.0.0.1:{port}"))
        .arg("--console-address")
        .arg(format!("127.0.0.1:{}", free_port()))
        .env("MINIO_ROOT_USER", ACCESS_KEY)
        .env("MINIO_ROOT_PASSWORD", SECRET_KEY);
    start(command, port, &dir.join("minio.log"), |port| {
        get(port, "localhost", "/minio/health/live").map(|response| response.status) == Ok(200)
    })
}

/// Starts vinyld in front of MinIO on `backend`. With `filter`, `vcl_hash`
/// calls the generated VCL, which also drops the edge's keys. A failed fetch
/// gets a body without vinyld's per-request XID, so the two daemons' errors
/// compare equal.
fn start_vinyld(tree: &Path, dir: &Path, name: &str, backend: u16, filter: bool) -> Server {
    let specta = dir.join("specta.vcl");
    fs::write(&specta, cases::vcl(false, Dialect::Vinyl)).expect("the generated VCL is written");
    let (include, hash) = if filter {
        (
            format!("include \"{}\";\n\n", specta.display()),
            "sub vcl_hash {\n    call specta_filter;\n}\n\n",
        )
    } else {
        (String::new(), "")
    };
    let main = format!(
        "vcl 4.1;\n\n\
         backend default {{ .host = \"127.0.0.1\"; .port = \"{backend}\"; }}\n\n\
         {include}\
         sub vcl_recv {{\n    return (pass);\n}}\n\n\
         {hash}\
         sub vcl_deliver {{\n    set resp.http.x-url = req.url;\n}}\n\n\
         sub vcl_backend_error {{\n    set beresp.body = \"vinyld: \" + beresp.reason;\n    return (deliver);\n}}\n"
    );
    let main_path = dir.join(format!("{name}.vcl"));
    fs::write(&main_path, main).expect("the VCL is written");
    let port = free_port();
    let mut command = Command::new(tree.join("bin").join("vinyld").join("vinyld"));
    command
        .args([
            "-F",
            "-j",
            "none",
            "-s",
            "malloc,32m",
            "-p",
            "auto_restart=off",
        ])
        .arg("-n")
        .arg(dir.join(format!("{name}-work")))
        .arg("-a")
        .arg(format!("127.0.0.1:{port}"))
        .arg("-f")
        .arg(&main_path);
    start(command, port, &dir.join(format!("{name}.log")), |port| {
        get(port, "localhost", "/").is_ok()
    })
}

/// Runs the AWS CLI against `endpoint` with an empty environment, MinIO's
/// credentials and path-style addressing, and returns its output.
fn aws(dir: &Path, endpoint: &str, args: &[&str]) -> String {
    let config = dir.join("aws-config");
    fs::write(&config, "[default]\ns3 =\n  addressing_style = path\n")
        .expect("the AWS config is written");
    let output = Command::new("aws")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir)
        .env("AWS_CONFIG_FILE", &config)
        .env("AWS_SHARED_CREDENTIALS_FILE", dir.join("aws-credentials"))
        .env("AWS_ACCESS_KEY_ID", ACCESS_KEY)
        .env("AWS_SECRET_ACCESS_KEY", SECRET_KEY)
        .env("AWS_REGION", "us-east-1")
        .env("AWS_EC2_METADATA_DISABLED", "true")
        .env("AWS_PAGER", "")
        .arg("--endpoint-url")
        .arg(endpoint)
        .args(args)
        .output()
        .expect("the AWS CLI runs");
    assert!(
        output.status.success(),
        "aws {args:?} failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// What a client sees of one response.
#[derive(Debug)]
struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Response {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The S3 error code in the body, such as `AccessDenied`.
    fn error_code(&self) -> Option<String> {
        let body = String::from_utf8_lossy(&self.body);
        let start = body.find("<Code>")? + "<Code>".len();
        let end = body.get(start..)?.find("</Code>")? + start;
        body.get(start..end).map(str::to_string)
    }

    /// Whether a client sees the same answer in `other`: the status, the
    /// headers a query can override, and the error code or the body.
    fn same_answer(&self, other: &Self) -> bool {
        self.status == other.status
            && HEADERS
                .iter()
                .all(|name| self.header(name) == other.header(name))
            && match (self.error_code(), other.error_code()) {
                (None, None) => self.body == other.body,
                (code, other_code) => code == other_code,
            }
    }
}

/// Sends `GET url` with `host` as its Host header to `port`, over HTTP/1.1.
fn get(port: u16, host: &str, url: &str) -> Result<Response, String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|error| error.to_string())?;
    let request = format!("GET {url} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|error| error.to_string())?;
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|error| error.to_string())?;
    parse(&raw)
}

fn parse(raw: &[u8]) -> Result<Response, String> {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or("no end of headers")?;
    let head = String::from_utf8_lossy(raw.get(..split).unwrap_or_default());
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or("no status")?;
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    let rest = raw.get(split + 4..).unwrap_or_default();
    let chunked = headers
        .iter()
        .any(|(key, value)| key == "transfer-encoding" && value.eq_ignore_ascii_case("chunked"));
    let body = if chunked {
        dechunk(rest)?
    } else {
        rest.to_vec()
    };
    Ok(Response {
        status,
        headers,
        body,
    })
}

fn dechunk(mut rest: &[u8]) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    loop {
        let line_end = rest
            .windows(2)
            .position(|window| window == b"\r\n")
            .ok_or("a chunk has no size line")?;
        let size = String::from_utf8_lossy(rest.get(..line_end).unwrap_or_default());
        let size = usize::from_str_radix(size.split(';').next().unwrap_or_default().trim(), 16)
            .map_err(|error| error.to_string())?;
        if size == 0 {
            return Ok(body);
        }
        let chunk = rest
            .get(line_end + 2..line_end + 2 + size)
            .ok_or("a chunk is cut short")?;
        body.extend_from_slice(chunk);
        rest = rest.get(line_end + 4 + size..).unwrap_or_default();
    }
}

/// The URLs to send: a seeded sample of the S3 case's generated URLs, the
/// presigned URL as it is and with parameters added around it, and
/// parameters S3 acts on for an anonymous GET.
fn corpus(path: &str, presigned: &str) -> Vec<String> {
    let s3 = CASES
        .iter()
        .position(|case| case.path == path)
        .expect("a case for the object");
    let mut runner = TestRunner::new_with_rng(
        Config::default(),
        TestRng::from_seed(RngAlgorithm::ChaCha, &SEED),
    );
    let strategy = cases::urls();
    let mut urls = Vec::with_capacity(SAMPLES + 32);
    while urls.len() < SAMPLES {
        let (index, url) = strategy
            .new_tree(&mut runner)
            .expect("the strategy yields URLs")
            .current();
        // A request line cannot hold a space or a control character.
        if index == s3 && url.bytes().all(|byte| byte > b' ' && byte != 0x7f) {
            urls.push(url);
        }
    }
    let query = presigned.split_once('?').map_or("", |(_, query)| query);
    urls.extend([
        presigned.to_string(),
        format!("{presigned}&utm_source=x"),
        format!("{path}?utm_source=x&{query}"),
        format!("{path}?{}", query.to_lowercase()),
        format!("{path}?utm_source=x&response-content-type=text/plain"),
        format!("{path}?RESPONSE-CONTENT-TYPE=text/plain&fbclid=1"),
        format!("{path}?response-content-disposition=attachment&_=1"),
        format!("{path}?versionId=null&utm_source=x"),
        format!("{path}?versionid=abc&gclid=1"),
        format!("{path}?partNumber=1&utm_source=x"),
        format!("{path}?partNumber=2"),
        format!("{path}?acl&utm_source=x"),
        format!("{path}?tagging"),
        format!("{path}?attributes"),
        format!("{path}?retention"),
        format!("{path}?legal-hold"),
        format!("{path}?uploadId=abc&utm_source=x"),
        format!("{path}?lambdaArn=arn:minio:s3-object-lambda::x:webhook"),
        format!("{path}?X-Amz-Algorithm=AWS4-HMAC-SHA256&utm_source=x"),
        format!("{path}?X-Amz-Credential=x&utm_source=x"),
        format!("{path}?AWSAccessKeyId=x&Expires=1&Signature=x"),
        format!("{path}?x-id=GetObject&utm_source=x"),
        format!("{path}?utm_source=x&fbclid=y"),
        format!("{path}?"),
        path.to_string(),
    ]);
    urls
}

#[test]
fn minio_answers_the_same_through_the_generated_vcl() {
    let Some(minio) = std::env::var_os("SPECTA_MINIO").map(PathBuf::from) else {
        eprintln!("skipped: set SPECTA_MINIO to a minio binary to run this test");
        return;
    };
    let Some(tree) = std::env::var_os("SPECTA_VINYL_TREE").map(PathBuf::from) else {
        eprintln!("skipped: set SPECTA_VINYL_TREE to a built vinyl-cache tree to run this test");
        return;
    };
    if Command::new("aws").arg("--version").output().is_err() {
        eprintln!("skipped: the AWS CLI is not on PATH");
        return;
    }

    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("specta-cache-key-minio");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("data")).expect("the scratch directory exists");
    let minio = start_minio(&minio, &dir);

    let body_path = dir.join("body");
    fs::write(&body_path, BODY).expect("the object body is written");
    let body_arg = body_path.display().to_string();
    let policy = format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow","Principal":{{"AWS":["*"]}},"Action":["s3:GetObject"],"Resource":["arn:aws:s3:::{BUCKET}/*"]}}]}}"#
    );
    let endpoint = format!("http://127.0.0.1:{}", minio.port);
    aws(
        &dir,
        &endpoint,
        &["s3api", "create-bucket", "--bucket", BUCKET],
    );
    aws(
        &dir,
        &endpoint,
        &[
            "s3api",
            "put-object",
            "--bucket",
            BUCKET,
            "--key",
            OBJECT,
            "--body",
            &body_arg,
            "--content-type",
            "video/mp4",
        ],
    );
    aws(
        &dir,
        &endpoint,
        &[
            "s3api",
            "put-bucket-policy",
            "--bucket",
            BUCKET,
            "--policy",
            &policy,
        ],
    );
    // Presigning needs no network, so the URL is signed for the test host,
    // which every request below sends as its Host header.
    let host = format!("{HOST}:{}", minio.port);
    let presigned = aws(
        &dir,
        &format!("http://{host}"),
        &[
            "s3",
            "presign",
            &format!("s3://{BUCKET}/{OBJECT}"),
            "--expires-in",
            "3600",
        ],
    );
    let presigned = presigned
        .strip_prefix(&format!("http://{host}"))
        .expect("the presigned URL names the endpoint")
        .to_string();

    let baseline = start_vinyld(&tree, &dir, "baseline", minio.port, false);
    let filtered = start_vinyld(&tree, &dir, "filtered", minio.port, true);

    let path = format!("/{BUCKET}/{OBJECT}");
    let case = CASES
        .iter()
        .find(|case| case.path == path)
        .expect("a case for the object");
    let mut statuses = BTreeMap::new();
    for url in corpus(&path, &presigned) {
        let forwarded = cases::expected(case, &url, 4096, false, Dialect::Vinyl);
        // The edge consumes its keys whatever the VCL does, so the answers to
        // keep are the ones for the URL without them.
        let consumed = cases::edge_consumed(&url, 4096);
        let model = cases::same_origin(case, &consumed, &forwarded, false);
        assert!(
            model.is_ok(),
            "the S3 model rejects {url} -> {forwarded}: {model:?}"
        );

        // MinIO answers the URL the VCL should hand on as it answers the
        // original.
        let direct = get(minio.port, &host, &consumed).expect("MinIO answers");
        let direct_forwarded = get(minio.port, &host, &forwarded).expect("MinIO answers");
        assert!(
            direct.same_answer(&direct_forwarded),
            "MinIO answers {url} with {direct:?} but {forwarded} with {direct_forwarded:?}"
        );

        // vinyld answers alike with and without the generated VCL, and the
        // VCL hands on the URL the spec expects.
        let plain = get(baseline.port, &host, &consumed).expect("the baseline vinyld answers");
        let through = get(filtered.port, &host, &url).expect("the filtering vinyld answers");
        assert!(
            plain.same_answer(&through),
            "vinyld answers {url} with {plain:?} alone but {through:?} with the VCL"
        );
        if let Some(handed_on) = through.header("x-url") {
            assert_eq!(
                handed_on, forwarded,
                "the VCL hands on another URL for {url}"
            );
        }
        if url == presigned {
            assert_eq!(direct.status, 200, "the presigned URL works directly");
            assert_eq!(
                through.status, 200,
                "the presigned URL works through the VCL"
            );
        }
        *statuses.entry(direct.status).or_insert(0_usize) += 1;
    }
    eprintln!("MinIO answers by status: {statuses:?}");
    // The corpus must reach every kind of answer, or it shows little.
    assert!(
        statuses.contains_key(&200) && statuses.contains_key(&403) && statuses.len() >= 3,
        "the corpus reached only {statuses:?}"
    );
}
