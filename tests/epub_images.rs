//! Images in EPUBs, prepared for the Xteink X4 (480x800, grayscale).

mod common;

use std::io::{Cursor, Read};

use common::TestApp;
use image::{DynamicImage, GenericImageView, ImageFormat, Rgb, RgbImage};
use wiremock::matchers::path;
use wiremock::{Mock, ResponseTemplate};

fn png(width: u32, height: u32, noisy: bool) -> Vec<u8> {
    let img = RgbImage::from_fn(width, height, |x, y| {
        if noisy {
            let v = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(97) as u8;
            Rgb([v, v.wrapping_mul(3), v.wrapping_add(80)])
        } else {
            Rgb([200, (x % 256) as u8, 30])
        }
    });
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(img)
        .write_to(&mut out, ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

async fn serve_image(app: &TestApp, at: &str, bytes: Vec<u8>) {
    Mock::given(path(at))
        .respond_with(ResponseTemplate::new(200).set_body_raw(bytes, "image/png"))
        .mount(&app.upstream)
        .await;
}

/// Subscribe to a one-Article feed whose body is `body`; returns the Feed page.
async fn article_with(app: &TestApp, body: &str) -> String {
    let rss = format!(
        r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Pics</title>
<item><guid>1</guid><title>Pictures</title><link>{}</link><description><![CDATA[{body}]]></description></item>
</channel></rss>"#,
        app.upstream_url("/post")
    );
    app.serve_also("/feed.xml", "application/rss+xml", rss)
        .await;
    let res = app.subscribe(&app.upstream_url("/feed.xml")).await;
    common::location(&res).to_owned()
}

struct Epub(zip::ZipArchive<Cursor<Vec<u8>>>);

impl Epub {
    fn file(&mut self, name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        self.0
            .by_name(name)
            .unwrap_or_else(|_| panic!("{name}"))
            .read_to_end(&mut out)
            .unwrap();
        out
    }

    fn chapter(&mut self) -> String {
        String::from_utf8(self.file("OEBPS/article.xhtml")).unwrap()
    }

    /// Images the chapter references, decoded.
    fn images(&mut self) -> Vec<(String, DynamicImage)> {
        let chapter = self.chapter();
        let page = common::Page::new(&chapter);
        page.attrs("img", "src")
            .into_iter()
            .map(|src| {
                let bytes = self.file(&format!("OEBPS/{src}"));
                let format = image::guess_format(&bytes).unwrap();
                assert_eq!(format, ImageFormat::Jpeg, "{src}");
                (src, image::load_from_memory(&bytes).unwrap())
            })
            .collect()
    }
}

async fn epub(app: &TestApp) -> Epub {
    let xml = app.opds("/opds/unread").await;
    let href = xml
        .split("href=\"")
        .map(|s| s.split('"').next().unwrap())
        .find(|h| h.ends_with(".epub"))
        .unwrap()
        .to_owned();
    let bytes = app
        .opds_raw(&href, Some("correct horse battery"))
        .await
        .bytes()
        .await
        .unwrap();
    Epub(zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap())
}

#[tokio::test]
async fn large_colour_images_become_480px_wide_grayscale_jpegs() {
    let app = TestApp::spawn_logged_in().await;
    serve_image(&app, "/big.png", png(1200, 800, false)).await;
    article_with(
        &app,
        &format!(
            r#"<p>Look:</p><img src="{}" alt="A big one">"#,
            app.upstream_url("/big.png")
        ),
    )
    .await;

    let images = epub(&app).await.images();

    assert_eq!(images.len(), 1);
    let (_, img) = &images[0];
    assert_eq!(img.dimensions(), (480, 320));
    assert!(
        img.color().channel_count() == 1,
        "grayscale, got {:?}",
        img.color()
    );
}

#[tokio::test]
async fn small_images_are_not_upscaled() {
    let app = TestApp::spawn_logged_in().await;
    serve_image(&app, "/small.png", png(200, 100, false)).await;
    article_with(
        &app,
        &format!(r#"<img src="{}">"#, app.upstream_url("/small.png")),
    )
    .await;

    let images = epub(&app).await.images();

    assert_eq!(images[0].1.dimensions(), (200, 100));
}

#[tokio::test]
async fn tracking_pixels_are_dropped() {
    let app = TestApp::spawn_logged_in().await;
    serve_image(&app, "/pixel.png", png(1, 1, false)).await;
    serve_image(&app, "/real.png", png(300, 200, false)).await;
    article_with(
        &app,
        &format!(
            r#"<img src="{}"><img src="{}">"#,
            app.upstream_url("/pixel.png"),
            app.upstream_url("/real.png")
        ),
    )
    .await;

    let images = epub(&app).await.images();

    assert_eq!(images.len(), 1);
    assert_eq!(images[0].1.dimensions(), (300, 200));
}

#[tokio::test]
async fn images_beyond_the_per_article_budget_are_left_out() {
    let app = TestApp::spawn_with(|c| c.epub_image_budget_bytes = 60_000).await;
    app.set_password("correct horse battery").await;
    // A plain 300x200 image compresses to a few KB; 480x400 of noise does
    // not fit in 60 KB on its own.
    serve_image(&app, "/a.png", png(300, 200, false)).await;
    serve_image(&app, "/b.png", png(480, 400, true)).await;
    article_with(
        &app,
        &format!(
            r#"<img src="{}"><img src="{}">"#,
            app.upstream_url("/a.png"),
            app.upstream_url("/b.png")
        ),
    )
    .await;

    let images = epub(&app).await.images();

    assert_eq!(images.len(), 1, "second image exceeds the budget");
    assert_eq!(images[0].1.dimensions(), (300, 200));
}

#[tokio::test]
async fn images_that_fail_to_load_are_skipped() {
    let app = TestApp::spawn_logged_in().await;
    serve_image(&app, "/ok.png", png(100, 100, false)).await;
    Mock::given(path("/broken.png"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&app.upstream)
        .await;
    Mock::given(path("/garbage.png"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("not an image", "image/png"))
        .mount(&app.upstream)
        .await;
    article_with(
        &app,
        &format!(
            r#"<img src="{}"><img src="{}"><img src="{}"><p>Text survives.</p>"#,
            app.upstream_url("/broken.png"),
            app.upstream_url("/garbage.png"),
            app.upstream_url("/ok.png")
        ),
    )
    .await;

    let mut epub = epub(&app).await;

    assert_eq!(epub.images().len(), 1);
    assert!(epub.chapter().contains("Text survives."));
}

#[tokio::test]
async fn a_feed_can_leave_images_out_of_epubs() {
    let app = TestApp::spawn_logged_in().await;
    serve_image(&app, "/big.png", png(600, 400, false)).await;
    let feed = article_with(
        &app,
        &format!(r#"<img src="{}">"#, app.upstream_url("/big.png")),
    )
    .await;

    app.post_form(
        &format!("{feed}/settings"),
        &[("title", ""), ("folder", ""), ("interval", "")],
    )
    .await;

    assert!(epub(&app).await.images().is_empty());
    assert!(app.upstream_requests("/big.png").await.is_empty());
}

#[tokio::test]
async fn images_are_included_by_default() {
    let app = TestApp::spawn_logged_in().await;
    let feed = article_with(&app, "<p>x</p>").await;

    let settings = app.page(&format!("{feed}/settings")).await;

    assert_eq!(
        settings.attrs("input[name=images][checked]", "name"),
        ["images"]
    );
}

#[tokio::test]
async fn repeat_downloads_come_from_the_cache() {
    let app = TestApp::spawn_logged_in().await;
    serve_image(&app, "/big.png", png(600, 400, false)).await;
    article_with(
        &app,
        &format!(r#"<img src="{}">"#, app.upstream_url("/big.png")),
    )
    .await;

    epub(&app).await;
    epub(&app).await;

    assert_eq!(app.upstream_requests("/big.png").await.len(), 1);
}

#[tokio::test]
async fn an_updated_article_gets_a_fresh_epub() {
    let app = TestApp::spawn_logged_in().await;
    let feed = article_with(&app, "<p>First version.</p>").await;
    assert!(epub(&app).await.chapter().contains("First version."));
    app.upstream.reset().await;
    article_with(&app, "<p>Second version.</p>").await;
    app.post_form(&format!("{feed}/refresh"), &[]).await;

    assert!(epub(&app).await.chapter().contains("Second version."));
}
