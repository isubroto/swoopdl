use std::sync::{Arc, mpsc};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn interrupted_form_then_retry_delivers_one_complete_package() {
    let body = include_str!("package.form").trim();
    let (tx, rx) = mpsc::channel();
    let listener = sdl_cnl::Listener::start(
        &tokio::runtime::Handle::current(),
        ([127, 0, 0, 1], 0).into(),
        Arc::new(move |found| tx.send(found).is_ok()),
    )
    .unwrap();
    for data in [&body[..body.len() - 12], body] {
        let mut socket = tokio::net::TcpStream::connect(listener.addr).await.unwrap();
        let request = format!(
            "POST /flash/add HTTP/1.1\r\nHost: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
            listener.addr,
            body.len()
        );
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut reply = String::new();
        if data != body {
            socket.shutdown().await.unwrap();
        }
        tokio::time::timeout(Duration::from_secs(5), socket.read_to_string(&mut reply))
            .await
            .unwrap()
            .unwrap();
        if data == body {
            assert!(reply.contains("success"));
        } else {
            assert!(rx.try_recv().is_err());
        }
    }
    let package = rx.try_recv().unwrap().package;
    assert_eq!(package.name, "Holiday");
    assert_eq!(package.links.len(), 2);
    assert_eq!(package.passwords, ["example"]);
    assert!(rx.try_recv().is_err());
}
