use std::{collections::VecDeque, process::Stdio, time::Duration};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    process::Command,
    sync::mpsc,
    time::timeout,
};

const MAGNET: &str =
    "magnet:?xt=urn:btih:731c229b48fb06a916de683ad3438637a4163ace&dn=Local%20fixture";
const SECRET: &str = "local +&= session";
const LOGIN: &str = "HTTP/1.1 200 OK\r\nSet-Cookie: SID=temporary; Path=/\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Length: 3\r\n\r\nOk.";
const FAILS: &str =
    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 6\r\n\r\nFails.";

enum Response {
    Wire(String),
    Disconnect,
    Stall,
}
impl From<&str> for Response {
    fn from(value: &str) -> Self {
        Self::Wire(value.to_owned())
    }
}

struct Received {
    route: String,
    headers: String,
    body: String,
}
async fn read(stream: &mut TcpStream) -> Received {
    let mut reader = BufReader::new(stream);
    let mut route = String::new();
    reader.read_line(&mut route).await.unwrap();
    let mut headers = String::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).await.unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        let line = line.to_ascii_lowercase();
        if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        headers.push_str(&line);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await.unwrap();
    Received {
        route,
        headers,
        body: String::from_utf8(body).unwrap(),
    }
}

async fn run(responses: Vec<Response>, op: &str, expected: &str) -> Vec<Received> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/proxy/qbt/", listener.local_addr().unwrap());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        let mut responses = VecDeque::from(responses);
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            tx.send(read(&mut stream).await).unwrap();
            match responses.pop_front().expect("unexpected request or retry") {
                Response::Wire(response) => {
                    // This fixture serves one request per TCP connection.
                    let response = response.replacen("\r\n", "\r\nConnection: close\r\n", 1);
                    stream.write_all(response.as_bytes()).await.unwrap();
                }
                Response::Disconnect => (),
                Response::Stall => tokio::time::sleep(Duration::from_secs(30)).await,
            }
        }
    });
    let mut input =
        json!({"operation":op,"endpoint":endpoint,"username":"fixture","password":SECRET});
    if op == "submit" {
        input["magnet"] = json!(MAGNET);
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_lune-qbittorrent"))
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&input).unwrap())
        .await
        .unwrap();
    let output = timeout(Duration::from_secs(19), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({"status":expected})
    );
    assert_eq!(
        output.status.code(),
        Some(if matches!(expected, "connected" | "submitted") {
            0
        } else {
            1
        })
    );
    assert!(output.stderr.is_empty());
    server.abort();
    assert!(
        server.await.unwrap_err().is_cancelled(),
        "unexpected replay"
    );
    let mut requests = Vec::new();
    while let Ok(request) = rx.try_recv() {
        requests.push(request);
    }
    let login = &requests[0];
    assert!(
        login
            .route
            .starts_with("POST /proxy/qbt/api/v2/auth/login ")
    );
    assert!(
        login
            .headers
            .contains("content-type: application/x-www-form-urlencoded")
    );
    let form: std::collections::HashMap<_, _> =
        url::form_urlencoded::parse(login.body.as_bytes()).collect();
    assert_eq!(&form["password"], SECRET);
    assert_eq!(&form["username"], "fixture");
    if let Some(next) = requests.get(1) {
        assert!(next.headers.contains("cookie: sid=temporary"));
        if op == "probe" {
            assert!(
                next.route
                    .starts_with("GET /proxy/qbt/api/v2/app/webapiVersion ")
            );
        } else {
            assert!(
                next.route
                    .starts_with("POST /proxy/qbt/api/v2/torrents/add ")
            );
            let values: Vec<_> = url::form_urlencoded::parse(next.body.as_bytes()).collect();
            assert_eq!(values, [("urls".into(), MAGNET.into())]);
        }
    }
    requests
}

#[tokio::test]
async fn legacy_success_and_status_200_failures() {
    assert_eq!(
        run(vec![LOGIN.into(), LOGIN.into()], "submit", "submitted")
            .await
            .len(),
        2
    );
    assert_eq!(
        run(vec![FAILS.into()], "probe", "login_failed").await.len(),
        1
    );
    assert_eq!(
        run(vec![LOGIN.into(), FAILS.into()], "submit", "rejected")
            .await
            .len(),
        2
    );
    let bad_login = LOGIN.replace("text/plain", "text/html");
    assert_eq!(
        run(vec![Response::Wire(bad_login)], "submit", "unavailable")
            .await
            .len(),
        1
    );
}

#[tokio::test]
async fn redirects_never_receive_login_or_session_credentials() {
    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect = format!(
        "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{}/capture\r\nContent-Length: 0\r\n\r\n",
        other.local_addr().unwrap()
    );
    assert_eq!(
        run(
            vec![Response::Wire(redirect.clone())],
            "submit",
            "unavailable"
        )
        .await
        .len(),
        1
    );
    for (op, error) in [("probe", "unavailable"), ("submit", "unconfirmed")] {
        assert_eq!(
            run(
                vec![LOGIN.into(), Response::Wire(redirect.clone())],
                op,
                error
            )
            .await
            .len(),
            2
        );
    }
    assert!(
        timeout(Duration::from_millis(100), other.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn ambiguous_or_rejected_sends_are_never_replayed() {
    for (response, expected) in [
        (Response::Disconnect, "unconfirmed"),
        (
            Response::Wire(LOGIN.replace("Content-Length: 3", "Content-Length: 60")),
            "unconfirmed",
        ),
        (
            "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n".into(),
            "rejected",
        ),
        (
            "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n".into(),
            "unconfirmed",
        ),
    ] {
        assert_eq!(
            run(vec![LOGIN.into(), response], "submit", expected)
                .await
                .len(),
            2
        );
    }
}

#[tokio::test]
async fn probes_require_authenticated_api_version_and_obey_deadline() {
    let version = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 4\r\n\r\n2.11";
    assert_eq!(
        run(vec![LOGIN.into(), version.into()], "probe", "connected")
            .await
            .len(),
        2
    );
    assert_eq!(
        run(vec![LOGIN.into(), LOGIN.into()], "probe", "unavailable")
            .await
            .len(),
        2
    );
    assert_eq!(
        run(vec![LOGIN.into(), Response::Stall], "probe", "timeout")
            .await
            .len(),
        2
    );
}

#[tokio::test]
async fn modern_counts_must_acknowledge_one_submission() {
    for (status, counts, expected) in [
        ("200 OK", [1, 0, 0], "submitted"),
        ("202 Accepted", [0, 1, 0], "submitted"),
        ("200 OK", [0, 0, 1], "rejected"),
        ("200 OK", [0, 0, 0], "unconfirmed"),
    ] {
        let [success, pending, failure] = counts;
        let body =
            json!({"success_count": success, "pending_count": pending, "failure_count": failure})
                .to_string();
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        assert_eq!(
            run(
                vec![LOGIN.into(), Response::Wire(reply)],
                "submit",
                expected
            )
            .await
            .len(),
            2
        );
    }
}
