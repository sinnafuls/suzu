use super::*;
use crate::index::Form;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, channel};

const LIST: &str = "# Index\n- [KE4](./m/in-ear/KE4) by m\n";

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("suzu-autoeq-{}-{name}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Gives these answers in turn, then stops listening. Requests come back out.
fn server(answers: Vec<Vec<u8>>) -> (String, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        for answer in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                let n = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..n]);
            }
            sender.send(String::from_utf8(request).unwrap()).unwrap();
            let _ = stream.write_all(&answer);
        }
    });
    (host, receiver)
}

fn answer(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}

fn client(folder: &Folder, host: &str) -> Client {
    Client::with_host(folder.0.clone(), host, false)
}

#[test]
fn the_index_is_kept_and_only_checked_when_asked() {
    let folder = Folder::new("index");
    let (host, requests) = server(vec![
        answer("200 OK", "ETag: \"one\"\r\n", LIST.as_bytes()),
        answer("304 Not Modified", "", b""),
    ]);
    let client = client(&folder, &host);
    assert_eq!(client.index(false).unwrap().index.models.len(), 1);
    assert!(
        !requests
            .recv()
            .unwrap()
            .to_lowercase()
            .contains("if-none-match")
    );
    // Now from the cache, without a request.
    assert!(client.index(false).unwrap().stale.is_none());
    assert!(requests.try_recv().is_err());
    let fetched = client.index(true).unwrap();
    assert!(fetched.stale.is_none() && fetched.index.models.len() == 1);
    assert!(requests.recv().unwrap().contains("\"one\""));
    // The server is gone: offline, but still usable.
    let fetched = client.index(true).unwrap();
    assert_eq!(fetched.stale, Some(Error::Offline));
    assert_eq!(fetched.index.models.len(), 1);
}

#[test]
fn a_day_old_index_is_checked_again() {
    let folder = Folder::new("day");
    let (host, requests) = server(vec![
        answer("200 OK", "ETag: \"one\"\r\n", LIST.as_bytes()),
        answer("304 Not Modified", "", b""),
    ]);
    let client = client(&folder, &host);
    client.index(false).unwrap();
    let tag = fs::File::options()
        .write(true)
        .open(folder.0.join("etag"))
        .unwrap();
    tag.set_modified(SystemTime::now() - DAY - Duration::from_secs(60))
        .unwrap();
    drop(tag);
    client.index(false).unwrap();
    client.index(false).unwrap();
    assert_eq!(requests.iter().count(), 2);
}

#[test]
fn bad_answers_never_replace_a_good_index() {
    let folder = Folder::new("bad");
    let huge = vec![b'x'; INDEX_LIMIT as usize + 10];
    let (host, _requests) = server(vec![
        answer("200 OK", "", LIST.as_bytes()),
        answer("200 OK", "", b"<html>Sign in to this network</html>"),
        answer("500 Oops", "", b""),
        answer("302 Found", "Location: http://127.0.0.1:9/\r\n", b""),
        answer("200 OK", "", &huge),
        answer("200 OK", "", b"\xff\xfe\xff"),
    ]);
    let client = client(&folder, &host);
    client.index(true).unwrap();
    for _ in 0..5 {
        let fetched = client.index(true).unwrap();
        assert!(
            matches!(fetched.stale, Some(Error::Bad(_))),
            "{:?}",
            fetched.stale
        );
        assert_eq!(fetched.index.models.len(), 1);
    }
    assert_eq!(fs::read_to_string(folder.0.join("INDEX.md")).unwrap(), LIST);
}

#[test]
fn presets_work_offline_once_opened() {
    let folder = Folder::new("preset");
    let measurement = Measurement {
        measurer: "m".into(),
        rig: None,
        form: Form::InEar,
        path: ["m", "B & K in-ear", "a (b) [c]: d?"]
            .map(String::from)
            .into(),
    };
    let huge = vec![b'x'; PRESET_LIMIT as usize + 1];
    let (host, requests) = server(vec![
        answer("404 Not Found", "", b""),
        answer("200 OK", "", &huge),
        answer("200 OK", "", b"Preamp: -1 dB\n"),
    ]);
    let client = client(&folder, &host);
    assert_eq!(client.preset(&measurement), Err(Error::Missing));
    assert!(matches!(client.preset(&measurement), Err(Error::Bad(_))));
    for _ in 0..2 {
        assert_eq!(client.preset(&measurement).unwrap(), "Preamp: -1 dB\n");
    }
    let request = requests.iter().last().unwrap();
    assert!(request.starts_with(
        "GET /jaakkopasanen/AutoEq/master/results/m/B%20%26%20K%20in-ear/a%20%28b%29%20%5Bc%5D%3A%20d%3F/a%20%28b%29%20%5Bc%5D%3A%20d%3F%20ParametricEQ.txt "
    ), "{request}");
    let other = Measurement {
        path: ["m", "in-ear", "never opened"].map(String::from).into(),
        ..measurement
    };
    assert_eq!(client.preset(&other), Err(Error::Offline));
}

#[test]
fn plain_http_is_refused() {
    let folder = Folder::new("http");
    let (host, requests) = server(vec![answer("200 OK", "", LIST.as_bytes())]);
    let client = Client::with_host(folder.0.clone(), &host, true);
    assert!(client.index(true).is_err());
    assert!(requests.try_recv().is_err());
}
