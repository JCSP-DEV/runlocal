//! The only part that listens to the network. It runs as the `runlocal-web` user, with no permissions, and
//! passes each request through a local socket to the agent, which checks who it is and what they may do.
use crate::db::{e, Res};
use crate::system::PANEL_PORT;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::net::SocketAddr;
use std::time::Duration;

pub const SOCKET: &str = "/run/runlocal/agent.sock";
/// Who is connecting. The agent trusts it because only this process can reach the socket.
pub const CLIENT_HEADER: &str = "x-runlocal-client";

pub async fn serve() -> Res<()> {
    #[allow(deprecated)] // the alternative, aws-lc, needs cmake to build
    let _ = rustls::crypto::ring::default_provider().install_default();
    let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file("/etc/runlocal/panel.crt", "/etc/runlocal/panel.key").await.map_err(e)?;
    let v6 = std::net::TcpListener::bind("[::]:0").is_ok(); // on Linux it also takes IPv4
    let addr = if v6 { SocketAddr::from(([0u16; 8], PANEL_PORT)) } else { SocketAddr::from(([0, 0, 0, 0], PANEL_PORT)) };
    println!("runlocal-web: listening on https://{addr}");
    let mut server = axum_server::bind_rustls(addr, tls);
    // Without this, connections that never send anything would pile up until no more fit.
    server.http_builder().http1().timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(20));
    server.serve(axum::Router::new().fallback(forward).into_make_service_with_connect_info::<SocketAddr>()).await.map_err(e)
}

async fn forward(ConnectInfo(addr): ConnectInfo<SocketAddr>, mut request: Request) -> Response {
    let headers = request.headers_mut();
    let forwarded: Vec<&str> = headers.get_all("x-forwarded-for").iter().filter_map(|v| v.to_str().ok()).collect();
    let ip = crate::panel::server::visitor(addr.ip().to_canonical(), &forwarded.join(","));
    headers.insert(CLIENT_HEADER, HeaderValue::from_str(&ip.to_string()).expect("an IP is ASCII"));
    headers.remove(header::EXPECT); // already answered by this side
    if !headers.contains_key(header::HOST) {
        headers.insert(header::HOST, HeaderValue::from_static("runlocal"));
    }
    let sent = async {
        let stream = tokio::net::UnixStream::connect(SOCKET).await.map_err(e)?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake::<_, Body>(TokioIo::new(stream)).await.map_err(e)?;
        tokio::spawn(connection);
        sender.send_request(request).await.map_err(e)
    };
    match sent.await {
        Ok(response) => response.map(Body::new),
        Err(error) => {
            eprintln!("runlocal-web: {error}");
            (StatusCode::BAD_GATEWAY, [(header::CONTENT_TYPE, "application/json")], r#"{"error":"RunLocal is restarting. Try again in a few seconds."}"#).into_response()
        }
    }
}
