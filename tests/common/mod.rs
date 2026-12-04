//! Test harness: the whole app in-process, driven over real HTTP.
//!
//! Fakes exist only at the outside world: a mock upstream HTTP server, an
//! injected clock, and an explicit "run due work" trigger instead of timers.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::Arc;

use rss_reader::clock::FakeClock;
use rss_reader::{App, Config};
use scraper::{Html, Selector};
use tempfile::TempDir;
use wiremock::matchers::path as path_is;
use wiremock::{Mock, MockServer, ResponseTemplate};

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
        Self::spawn_with(|_| {}).await
    }

    /// A fresh instance with adjusted configuration.
    pub async fn spawn_with(configure: impl FnOnce(&mut Config)) -> TestApp {
        Self::spawn_with_upstream(|config, _| configure(config)).await
    }

    /// Like [`spawn_with`], also given the mock upstream's base URL.
    pub async fn spawn_with_upstream(configure: impl FnOnce(&mut Config, &str)) -> TestApp {
        Self::spawn_configured(Arc::new(TempDir::new().unwrap()), configure).await
    }

    /// Start another instance on the same data directory (simulates a restart).
    pub async fn restart(&self) -> TestApp {
        Self::spawn_in(self.data_dir.clone()).await
    }

    async fn spawn_in(data_dir: Arc<TempDir>) -> TestApp {
        Self::spawn_configured(data_dir, |_, _| {}).await
    }

    async fn spawn_configured(
        data_dir: Arc<TempDir>,
        configure: impl FnOnce(&mut Config, &str),
    ) -> TestApp {
        let upstream = MockServer::start().await;
        let mut config = Config {
            data_dir: data_dir.path().to_path_buf(),
            fetch_timeout_seconds: 1,
            ..Config::default()
        };
        configure(&mut config, &upstream.uri());
        let clock = Arc::new(FakeClock::new("2026-01-01T00:00:00Z".parse().unwrap()));
        let app = App::build(&config, clock.clone())
            .await
            .expect("app builds");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = app.router();
        tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap()
        });

        TestApp {
            addr,
            app,
            clock,
            upstream,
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

    /// Same-origin multipart upload of one file field.
    pub async fn post_file(
        &self,
        path: &str,
        field: &str,
        file_name: &str,
        body: &str,
    ) -> reqwest::Response {
        let part = reqwest::multipart::Part::text(body.to_owned()).file_name(file_name.to_owned());
        self.client
            .post(self.url(path))
            .header("Origin", format!("http://{}", self.addr))
            .header("Sec-Fetch-Site", "same-origin")
            .multipart(reqwest::multipart::Form::new().part(field.to_owned(), part))
            .send()
            .await
            .unwrap()
    }

    /// Submit the form matching `selector` on `page`.
    pub async fn submit(&self, page: &Page, selector: &str) -> reqwest::Response {
        let (action, fields) = page.form(selector);
        let pairs: Vec<(&str, &str)> = fields
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        self.post_form(&action, &pairs).await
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

    /// A fresh instance with the owner already logged in.
    pub async fn spawn_logged_in() -> TestApp {
        let app = Self::spawn().await;
        app.set_password("correct horse battery").await;
        app
    }

    /// Serve `body` from the mock upstream at `path`, replacing anything
    /// previously served there.
    pub async fn serve(&self, path: &str, content_type: &str, body: impl Into<String>) {
        self.upstream.reset().await;
        self.serve_also(path, content_type, body).await;
    }

    /// Serve an additional upstream path without clearing existing ones.
    pub async fn serve_also(&self, path: &str, content_type: &str, body: impl Into<String>) {
        Mock::given(path_is(path))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body.into(), content_type))
            .mount(&self.upstream)
            .await;
    }

    /// Serve an arbitrary response at `path`, replacing anything served before.
    pub async fn serve_response(&self, path: &str, response: ResponseTemplate) {
        self.upstream.reset().await;
        Mock::given(path_is(path))
            .respond_with(response)
            .mount(&self.upstream)
            .await;
    }

    /// Requests the upstream server has received for `path`, oldest first.
    pub async fn upstream_requests(&self, path: &str) -> Vec<wiremock::Request> {
        self.upstream
            .received_requests()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.url.path() == path)
            .collect()
    }

    /// Advance the fake clock and run whatever background work is now due.
    pub async fn advance(&self, by: chrono::Duration) {
        self.clock.advance(by);
        self.app.run_due_work().await.unwrap();
    }

    /// The instance's data directory.
    pub fn data_dir(&self) -> &std::path::Path {
        self.data_dir.path()
    }

    pub fn upstream_url(&self, path: &str) -> String {
        format!("{}{}", self.upstream.uri(), path)
    }

    /// Subscribe through the web UI; returns the response to the form post.
    pub async fn subscribe(&self, url: &str) -> reqwest::Response {
        self.post_form("/feeds", &[("url", url)]).await
    }

    /// Subscribe to an RSS feed served upstream at `path` with the given
    /// title and item titles; returns the Feed's page path.
    pub async fn feed_with(&self, path: &str, title: &str, items: &[&str]) -> String {
        let items: String = items
            .iter()
            .map(|t| format!("<item><guid>{path}{t}</guid><title>{t}</title></item>"))
            .collect();
        self.serve_also(
            path,
            "application/rss+xml",
            format!(r#"<?xml version="1.0"?><rss version="2.0"><channel><title>{title}</title>{items}</channel></rss>"#),
        )
        .await;
        let res = self.subscribe(&self.upstream_url(path)).await;
        assert_eq!(res.status(), 303, "subscribe {path}");
        location(&res).to_owned()
    }

    /// GET an OPDS path as an e-reader would: HTTP Basic, no cookies.
    pub async fn opds_raw(&self, path: &str, password: Option<&str>) -> reqwest::Response {
        let mut req = reqwest::Client::new().get(self.url(path));
        if let Some(password) = password {
            req = req.basic_auth("reader", Some(password));
        }
        req.send().await.unwrap()
    }

    /// GET an OPDS catalog path with the owner password; returns the XML.
    pub async fn opds(&self, path: &str) -> String {
        let res = self.opds_raw(path, Some("correct horse battery")).await;
        assert_eq!(res.status(), 200, "GET {path}");
        res.text().await.unwrap()
    }

    pub async fn page(&self, path: &str) -> Page {
        let res = self.get(path).await;
        assert_eq!(res.status(), 200, "GET {path}");
        Page::new(&res.text().await.unwrap())
    }

    /// Open an Article as a browser would: load the page, then perform the
    /// request the page fires on load (marking it Read).
    pub async fn open_article(&self, href: &str) -> Page {
        let page = self.page(href).await;
        for on_load in page.attrs("[hx-trigger~=load][hx-post]", "hx-post") {
            let res = self
                .client
                .post(self.url(&on_load))
                .header("Sec-Fetch-Site", "same-origin")
                .header("HX-Request", "true")
                .send()
                .await
                .unwrap();
            assert!(
                res.status().is_success(),
                "on-load POST {on_load}: {}",
                res.status()
            );
        }
        page
    }
}

/// A parsed HTML page.
pub struct Page(Html);

impl Page {
    pub fn new(html: &str) -> Page {
        Page(Html::parse_document(html))
    }

    /// Trimmed text of every element matching `selector`, in document order.
    pub fn texts(&self, selector: &str) -> Vec<String> {
        let sel = Selector::parse(selector).unwrap();
        self.0
            .select(&sel)
            .map(|e| {
                e.text()
                    .collect::<String>()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    }

    pub fn text(&self, selector: &str) -> String {
        let texts = self.texts(selector);
        assert_eq!(
            texts.len(),
            1,
            "expected exactly one {selector}, got {texts:?}"
        );
        texts.into_iter().next().unwrap()
    }

    pub fn attrs(&self, selector: &str, attr: &str) -> Vec<String> {
        let sel = Selector::parse(selector).unwrap();
        self.0
            .select(&sel)
            .filter_map(|e| e.value().attr(attr).map(str::to_owned))
            .collect()
    }

    /// The action and field values of the form matching `selector`, as a
    /// browser would submit it.
    pub fn form(&self, selector: &str) -> (String, Vec<(String, String)>) {
        let sel = Selector::parse(selector).unwrap();
        let form = self
            .0
            .select(&sel)
            .next()
            .unwrap_or_else(|| panic!("no form {selector}"));
        let inputs = Selector::parse("input[name], select[name], textarea[name]").unwrap();
        let fields = form
            .select(&inputs)
            .filter(|i| {
                // Browsers only submit checked checkboxes and radios.
                let kind = i.value().attr("type").unwrap_or_default();
                !matches!(kind, "checkbox" | "radio") || i.value().attr("checked").is_some()
            })
            .map(|i| {
                let name = i.value().attr("name").unwrap().to_owned();
                (name, i.value().attr("value").unwrap_or_default().to_owned())
            })
            .collect();
        (
            form.value().attr("action").unwrap_or_default().to_owned(),
            fields,
        )
    }

    pub fn html(&self, selector: &str) -> String {
        let sel = Selector::parse(selector).unwrap();
        self.0.select(&sel).map(|e| e.inner_html()).collect()
    }

    /// The href of the link whose text is exactly `text`.
    pub fn link(&self, text: &str) -> String {
        let sel = Selector::parse("a").unwrap();
        self.0
            .select(&sel)
            .find(|a| a.text().collect::<String>().trim() == text)
            .and_then(|a| a.value().attr("href"))
            .unwrap_or_else(|| panic!("no link with text {text:?}"))
            .to_owned()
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

/// MCP helpers: tokens are created through the web UI, tools are called
/// through a real rmcp client over HTTP.
pub mod mcp {
    use rmcp::model::{CallToolRequestParams, CallToolResult, ClientConfig};
    use rmcp::service::RunningService;
    use rmcp::transport::StreamableHttpClientTransport;
    use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
    use rmcp::{RoleClient, ServiceExt};
    use serde_json::Value;

    use super::{Page, TestApp};

    pub type Client = RunningService<RoleClient, ClientConfig>;

    /// Create an agent token in the web UI and return its secret.
    pub async fn token(app: &TestApp, name: &str) -> String {
        let res = app.post_form("/agents", &[("name", name)]).await;
        assert_eq!(res.status(), 200, "token creation");
        Page::new(&res.text().await.unwrap()).text(".new-token code")
    }

    pub async fn connect(app: &TestApp, token: &str) -> Client {
        let config = StreamableHttpClientTransportConfig::with_uri(app.url("/mcp"))
            .auth_header(token.to_owned());
        let transport = StreamableHttpClientTransport::from_config(config);
        ClientConfig::default()
            .serve(transport)
            .await
            .expect("MCP client connects")
    }

    pub async fn client(app: &TestApp) -> Client {
        let token = token(app, "test agent").await;
        connect(app, &token).await
    }

    pub async fn call_raw(client: &Client, tool: &str, args: Value) -> CallToolResult {
        let args = args.as_object().cloned().unwrap_or_default();
        client
            .call_tool(CallToolRequestParams::new(tool.to_owned()).with_arguments(args))
            .await
            .expect("tool call transported")
    }

    /// Call a tool that must succeed; returns its structured result.
    pub async fn call(client: &Client, tool: &str, args: Value) -> Value {
        let result = call_raw(client, tool, args).await;
        assert_ne!(result.is_error, Some(true), "{tool} failed: {result:?}");
        result
            .structured_content
            .unwrap_or_else(|| panic!("{tool} returned no structured content"))
    }
}
