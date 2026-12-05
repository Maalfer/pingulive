use crate::agent_api::{self, AgentApiState};
use crate::compositor::Compositor;
use anyhow::{Context, Result};
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, Response, StatusCode};
use axum::routing::get;
use axum::Router;
use bytes::Bytes;
use tokio_stream::wrappers::WatchStream;
use tokio_stream::StreamExt;

pub fn bind_preview_listener(preferred_port: u16) -> Result<(std::net::TcpListener, u16)> {
    let preferred_addr = format!("127.0.0.1:{preferred_port}");
    let listener = match std::net::TcpListener::bind(&preferred_addr) {
        Ok(l) => l,
        Err(_) => std::net::TcpListener::bind("127.0.0.1:0")
            .context("No se pudo abrir ningún puerto local para el preview")?,
    };
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    Ok((listener, port))
}

pub async fn serve_preview(
    compositor: Compositor,
    agent_api_state: AgentApiState,
    std_listener: std::net::TcpListener,
) -> Result<()> {
    let listener = tokio::net::TcpListener::from_std(std_listener)?;
    let port = listener.local_addr()?.port();
    let app = Router::new()
        .route("/preview", get(preview_stream))
        .route("/preview.jpg", get(preview_jpg))
        .route("/workspace.jpg", get(workspace_jpg))
        .route("/preview.b64", get(preview_b64))
        .with_state(compositor)
        .merge(agent_api::router(agent_api_state));

    tracing::info!("Preview de escena en http://127.0.0.1:{port}/preview");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn preview_jpg(State(compositor): State<Compositor>, headers: HeaderMap) -> Response<Body> {
    let Some((seq, frame)) = compositor.latest_jpeg() else {
        return Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header(header::CONTENT_TYPE, "text/plain")
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .body(Body::from("preview no disponible"))
            .unwrap();
    };

    let etag = format!("\"{seq}\"");
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == etag)
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, "ETag, X-Frame-Seq")
            .body(Body::empty())
            .unwrap();
    }

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/jpeg")
        .header(header::CACHE_CONTROL, "no-store, no-cache, must-revalidate")
        .header(header::ETAG, etag)
        .header("X-Frame-Seq", seq.to_string())
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, "ETag, X-Frame-Seq")
        .body(Body::from(frame))
        .unwrap()
}

async fn workspace_jpg(State(compositor): State<Compositor>, headers: HeaderMap) -> Response<Body> {
    let Some((seq, frame, stage_rect)) = compositor.latest_workspace_jpeg().await else {
        return Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header(header::CONTENT_TYPE, "text/plain")
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .body(Body::from("preview no disponible"))
            .unwrap();
    };

    let stage_rect = format!(
        "{:.6},{:.6},{:.6},{:.6}",
        stage_rect[0], stage_rect[1], stage_rect[2], stage_rect[3]
    );
    let etag = format!("\"workspace-{seq}\"");
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == etag)
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header("X-Stage-Rect", stage_rect)
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, "ETag, X-Stage-Rect")
            .body(Body::empty())
            .unwrap();
    }

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/jpeg")
        .header(header::CACHE_CONTROL, "no-store, no-cache, must-revalidate")
        .header(header::ETAG, etag)
        .header("X-Stage-Rect", stage_rect)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, "ETag, X-Stage-Rect")
        .body(Body::from(frame))
        .unwrap()
}

async fn preview_b64(State(compositor): State<Compositor>) -> Response<Body> {
    let Some((_, frame)) = compositor.latest_jpeg() else {
        return Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header(header::CONTENT_TYPE, "text/plain")
            .body(Body::from("no frame"))
            .unwrap();
    };
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let b64 = STANDARD.encode(&frame);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/plain")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(Body::from(b64))
        .unwrap()
}

async fn preview_stream(State(compositor): State<Compositor>) -> Response<Body> {
    let guard = compositor.add_mjpeg_client();
    let rx = compositor.subscribe_jpeg();
    let stream = WatchStream::new(rx).filter_map(move |frame| {
        let _keep_alive = &guard;
        if frame.is_empty() {
            None
        } else {
            let mut part = Vec::with_capacity(frame.len() + 64);
            part.extend_from_slice(b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length: ");
            part.extend_from_slice(frame.len().to_string().as_bytes());
            part.extend_from_slice(b"\r\n\r\n");
            part.extend_from_slice(&frame);
            part.extend_from_slice(b"\r\n");
            Some(Ok::<_, std::io::Error>(Bytes::from(part)))
        }
    });

    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            "multipart/x-mixed-replace; boundary=frame",
        )
        .header(header::CACHE_CONTROL, "no-store, no-cache, must-revalidate")
        .body(Body::from_stream(stream))
        .unwrap()
}
