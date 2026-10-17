use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::Duration;
use webcore::frame::EngineFrame;
use webcore::types::{PendingStylesheetResult, StylesheetUpdateKind};

const TIMEOUT: Duration = Duration::from_secs(5);

fn request(socket: &mut TcpStream) {
    socket.set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut bytes = [0; 4096];
    socket.read(&mut bytes).unwrap();
}

fn subscribe(url: &str) -> mpsc::Receiver<PendingStylesheetResult> {
    let mut frame = EngineFrame::empty(320.0, 200.0);
    frame.start_streaming("http://example.test/");
    frame.feed_html_chunk(format!("<body><link rel=stylesheet href='{url}'>").as_bytes());
    let receiver = frame.doc.pending_stylesheets.take().unwrap();
    frame.finish_loading();
    // This test owns the delivery receiver rather than polling the frame.
    // Release the frame's reusable sender so worker completion closes it.
    drop(frame);
    receiver
}

fn assert_prepared(update: &PendingStylesheetResult) {
    let (author, slot) = update.prepared.as_ref().expect("production worker must prepare copies");
    for copy in [author, slot] {
        assert_eq!(copy.rules.len(), update.sheet.rules.len());
        for (original, copied) in update.sheet.rules.iter().zip(&copy.rules) {
            assert_eq!(original.original_selector, copied.original_selector);
            assert_eq!(original.declarations, copied.declarations);
        }
    }
}

fn drain(receiver: &mpsc::Receiver<PendingStylesheetResult>) -> Vec<PendingStylesheetResult> {
    let mut updates = Vec::new();
    loop {
        match receiver.recv_timeout(TIMEOUT) {
            Ok(update) => {
                assert_prepared(&update);
                updates.push(update);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return updates,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("stylesheet worker did not finish"),
        }
    }
}

#[test]
fn streamed_link_prepares_fragments_before_css_eof_and_cache_hit() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/early.css", listener.local_addr().unwrap());
    let (release_tx, release_rx) = mpsc::channel();
    let prefix = ".ready{color:red}";
    let tail = ".late{color:blue}";
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        request(&mut socket);
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/css\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{prefix}", prefix.len() + tail.len()).unwrap();
        socket.flush().unwrap();
        release_rx.recv_timeout(TIMEOUT).unwrap();
        socket.write_all(tail.as_bytes()).unwrap();
    });
    let receiver = subscribe(&url);
    let early = receiver.recv_timeout(TIMEOUT).unwrap();
    assert_prepared(&early);
    assert_eq!(early.sheet.rules[0].original_selector, ".ready");
    release_tx.send(()).unwrap();
    let later = drain(&receiver);
    assert!(later.iter().any(|update| update.sheet.rules.iter()
        .any(|rule| rule.original_selector == ".late")));
    server.join().unwrap();

    // The server is gone: the second delivery must come from the parsed cache.
    let cached_receiver = subscribe(&url);
    let cached = drain(&cached_receiver);
    assert_eq!(cached.len(), 1);
    assert_eq!(cached[0].sheet.rules.len(), 2);
}

#[test]
fn streamed_link_prepares_failed_stream_replacement() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/retry.css", listener.local_addr().unwrap());
    let (release_tx, release_rx) = mpsc::channel();
    let partial = ".partial{color:red}";
    let replacement = ".replacement{color:blue}";
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        request(&mut socket);
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/css\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{partial}", partial.len() + 100).unwrap();
        socket.flush().unwrap();
        release_rx.recv_timeout(TIMEOUT).unwrap();
        drop(socket);
        let (mut socket, _) = listener.accept().unwrap();
        request(&mut socket);
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/css\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{replacement}", replacement.len()).unwrap();
    });
    let receiver = subscribe(&url);
    let early = receiver.recv_timeout(TIMEOUT).unwrap();
    assert_prepared(&early);
    assert_eq!(early.sheet.rules[0].original_selector, ".partial");
    release_tx.send(()).unwrap();
    let updates = drain(&receiver);
    let replaced = updates.iter().find(|update| update.kind == StylesheetUpdateKind::Replace)
        .expect("failed stream must replace its partial rules");
    assert_eq!(replaced.sheet.rules.len(), 1);
    assert_eq!(replaced.sheet.rules[0].original_selector, ".replacement");
    server.join().unwrap();
}
