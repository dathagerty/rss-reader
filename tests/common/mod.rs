//! Test harness: the whole app in-process, driven over real HTTP.
//!
//! Fakes exist only at the outside world: a mock upstream HTTP server, an
//! injected clock, and an explicit "run due work" trigger instead of timers.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::Arc;

use rss_reader::clock::FakeClock;
use rss_reader::{App, Config};
use tempfile::TempDir;
use wiremock::MockServer;

pub struct TestApp {
    pub addr: SocketAddr,
    pub app: App,
    pub clock: Arc<FakeClock>,
    pub upstream: MockServer,
    /// Browser-like client: keeps cookies, does not follow redirects.
    pub client: reqwest::Client,
    data_dir: Arc<TempDir>,
}

impl TestApp {
    pub async fn spawn() -> TestApp {
        Self::spawn_in(Arc::new(TempDir::new().unwrap())).await
    }

    /// Start another instance on the same data directory (simulates a restart).
    pub async fn restart(&self) -> TestApp {
        Self::spawn_in(self.data_dir.clone()).await
    }

    async fn spawn_in(data_dir: Arc<TempDir>) -> TestApp {
        let config = Config {
            data_dir: data_dir.path().to_path_buf(),
            ..Config::default()
        };
        let clock = Arc::new(FakeClock::new("2026-01-01T00:00:00Z".parse().unwrap()));
        let app = App::build(&config, clock.clone())
            .await
            .expect("app builds");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = app.router();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        TestApp {
            addr,
            app,
            clock,
            upstream: MockServer::start().await,
            client: Self::new_client(),
            data_dir,
        }
    }

    /// A second browser talking to the same running instance.
    pub fn spawn_client_for(other: &TestApp) -> Visitor {
        Visitor {
            addr: other.addr,
            client: Self::new_client(),
        }
    }

    pub fn new_client() -> reqwest::Client {
        reqwest::Client::builder()
            .cookie_store(true)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap()
    }

    fn visitor(&self) -> Visitor {
        Visitor {
            addr: self.addr,
            client: self.client.clone(),
        }
    }

    pub fn url(&self, path: &str) -> String {
        self.visitor().url(path)
    }

    pub async fn get(&self, path: &str) -> reqwest::Response {
        self.visitor().get(path).await
    }

    pub async fn post_form(&self, path: &str, form: &[(&str, &str)]) -> reqwest::Response {
        self.visitor().post_form(path, form).await
    }

    /// Complete first-run setup; the client is left logged in.
    pub async fn set_password(&self, password: &str) {
        let res = self
            .post_form("/setup", &[("password", password), ("confirm", password)])
            .await;
        assert_eq!(res.status(), 303, "setup should redirect");
    }

    pub async fn login(&self, password: &str) -> reqwest::Response {
        self.visitor().login(password).await
    }
}

/// A browser session against a running instance.
pub struct Visitor {
    addr: SocketAddr,
    pub client: reqwest::Client,
}

impl Visitor {
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    pub async fn get(&self, path: &str) -> reqwest::Response {
        self.client.get(self.url(path)).send().await.unwrap()
    }

    /// Same-origin form POST, as a browser submitting one of our own forms.
    pub async fn post_form(&self, path: &str, form: &[(&str, &str)]) -> reqwest::Response {
        self.client
            .post(self.url(path))
            .header("Origin", format!("http://{}", self.addr))
            .header("Sec-Fetch-Site", "same-origin")
            .form(form)
            .send()
            .await
            .unwrap()
    }

    pub async fn login(&self, password: &str) -> reqwest::Response {
        self.post_form("/login", &[("password", password)]).await
    }
}

pub fn location(res: &reqwest::Response) -> &str {
    res.headers()
        .get("location")
        .expect("location header")
        .to_str()
        .unwrap()
}
