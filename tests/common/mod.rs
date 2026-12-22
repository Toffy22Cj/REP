#![allow(dead_code)]

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use rep_server::config::AppConfig;
use rep_server::init_app;
use rep_server::state::AppState;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use tempfile::TempDir;
use tower::ServiceExt;

pub struct TestApp {
    pub router: Router,
    pub state: Arc<AppState>,
    pub _temp: TempDir,
}

impl TestApp {
    pub async fn new() -> Self {
        let temp = TempDir::new().expect("tempdir");
        let cfg = AppConfig::for_testing(temp.path());
        Self::with_config(cfg, temp).await
    }

    pub async fn with_demo() -> Self {
        let temp = TempDir::new().expect("tempdir");
        let mut cfg = AppConfig::for_testing(temp.path());
        cfg.seed_demo = true;
        Self::with_config(cfg, temp).await
    }

    pub async fn with_config(cfg: AppConfig, temp: TempDir) -> Self {
        let (router, state, _rx) = init_app(cfg).await.expect("init_app");
        Self {
            router,
            state,
            _temp: temp,
        }
    }

    pub async fn send(&self, req: Request<Body>) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let resp = self
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("oneshot response");
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = resp
            .into_body()
            .collect()
            .await
            .expect("body collect")
            .to_bytes()
            .to_vec();
        (status, headers, bytes)
    }

    pub async fn request_json(
        &self,
        method: Method,
        uri: &str,
        body: Option<Value>,
        token: Option<&str>,
    ) -> (StatusCode, Value) {
        let (status, _, bytes) = self
            .request_raw(method, uri, body.map(|v| serde_json::to_vec(&v).unwrap()), Some("application/json"), token, None)
            .await;
        let val = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                Value::String(String::from_utf8_lossy(&bytes).to_string())
            })
        };
        (status, val)
    }

    pub async fn request_raw(
        &self,
        method: Method,
        uri: &str,
        body: Option<Vec<u8>>,
        content_type: Option<&str>,
        token: Option<&str>,
        remote_ip: Option<SocketAddr>,
    ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(ct) = content_type {
            builder = builder.header(header::CONTENT_TYPE, ct);
        }
        if let Some(tok) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {tok}"));
        }
        let mut req = builder
            .body(Body::from(body.unwrap_or_default()))
            .expect("build request");
        if let Some(addr) = remote_ip {
            req.extensions_mut().insert(ConnectInfo(addr));
        }
        self.send(req).await
    }

    pub async fn get(&self, uri: &str, token: Option<&str>) -> (StatusCode, Value) {
        self.request_json(Method::GET, uri, None, token).await
    }

    pub async fn post(&self, uri: &str, body: Value, token: Option<&str>) -> (StatusCode, Value) {
        self.request_json(Method::POST, uri, Some(body), token).await
    }

    pub async fn put(
        &self,
        uri: &str,
        body: Option<Value>,
        token: Option<&str>,
    ) -> (StatusCode, Value) {
        self.request_json(Method::PUT, uri, body, token).await
    }

    pub async fn delete(&self, uri: &str, token: Option<&str>) -> (StatusCode, Value) {
        self.request_json(Method::DELETE, uri, None, token).await
    }

    pub async fn login(&self, ident: &str, password: &str) -> (StatusCode, Value) {
        self.post(
            "/api/auth/login",
            json!({ "identificacion": ident, "password": password }),
            None,
        )
        .await
    }

    pub async fn login_token(&self, ident: &str, password: &str) -> String {
        let (st, val) = self.login(ident, password).await;
        assert_eq!(st, StatusCode::OK, "login failed for {ident}: {val}");
        val["token"].as_str().expect("token string").to_string()
    }

    pub async fn admin_token(&self) -> String {
        self.login_token("22", "AdminTest123").await
    }

    pub fn build_multipart(
        boundary: &str,
        text_fields: &[(&str, &str)],
        file: Option<(&str, &str, &str, &[u8])>,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, val) in text_fields {
            out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            out.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{val}\r\n")
                    .as_bytes(),
            );
        }
        if let Some((field_name, filename, content_type, data)) = file {
            out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            out.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
                )
                .as_bytes(),
            );
            out.extend_from_slice(data);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        out
    }
}
