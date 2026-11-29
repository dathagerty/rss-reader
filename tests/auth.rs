mod common;

use common::{TestApp, location};

#[tokio::test]
async fn fresh_instance_sends_every_page_to_password_setup() {
    let app = TestApp::spawn().await;

    let res = app.get("/").await;

    assert_eq!(res.status(), 303);
    assert_eq!(location(&res), "/setup");
}

#[tokio::test]
async fn setting_the_password_logs_the_owner_in() {
    let app = TestApp::spawn().await;

    app.set_password("correct horse battery").await;

    assert_eq!(app.get("/").await.status(), 200);
}

#[tokio::test]
async fn after_setup_other_visitors_must_log_in() {
    let app = TestApp::spawn().await;
    app.set_password("correct horse battery").await;

    let stranger = TestApp::new_client();
    let res = stranger.get(app.url("/")).send().await.unwrap();

    assert_eq!(res.status(), 303);
    assert_eq!(location(&res), "/login");
}

#[tokio::test]
async fn setup_cannot_be_used_to_replace_an_existing_password() {
    let app = TestApp::spawn().await;
    app.set_password("correct horse battery").await;

    let attacker = TestApp::spawn_client_for(&app);
    attacker
        .post_form(
            "/setup",
            &[("password", "attacker pass"), ("confirm", "attacker pass")],
        )
        .await;

    assert_eq!(attacker.login("attacker pass").await.status(), 401);
    assert_eq!(attacker.login("correct horse battery").await.status(), 303);
}

#[tokio::test]
async fn setup_rejects_mismatched_or_short_passwords() {
    let app = TestApp::spawn().await;

    let mismatch = app
        .post_form(
            "/setup",
            &[("password", "long enough 1"), ("confirm", "long enough 2")],
        )
        .await;
    let short = app
        .post_form("/setup", &[("password", "short"), ("confirm", "short")])
        .await;

    assert_eq!(mismatch.status(), 422);
    assert_eq!(short.status(), 422);
    assert_eq!(location(&app.get("/").await), "/setup");
}

#[tokio::test]
async fn wrong_password_is_rejected() {
    let app = TestApp::spawn().await;
    app.set_password("correct horse battery").await;
    let visitor = TestApp::spawn_client_for(&app);

    let res = visitor.login("wrong horse battery").await;

    assert_eq!(res.status(), 401);
    assert_eq!(location(&visitor.get("/").await), "/login");
}

#[tokio::test]
async fn correct_password_logs_in() {
    let app = TestApp::spawn().await;
    app.set_password("correct horse battery").await;
    let visitor = TestApp::spawn_client_for(&app);

    let res = visitor.login("correct horse battery").await;

    assert_eq!(location(&res), "/");
    assert_eq!(visitor.get("/").await.status(), 200);
}

#[tokio::test]
async fn session_cookie_is_http_only_and_same_site() {
    let app = TestApp::spawn().await;
    app.set_password("correct horse battery").await;
    let visitor = TestApp::spawn_client_for(&app);

    let res = visitor.login("correct horse battery").await;

    let cookie = res.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    assert!(cookie.contains("httponly"), "{cookie}");
    assert!(cookie.contains("samesite=lax"), "{cookie}");
}

#[tokio::test]
async fn logging_out_ends_the_session_even_if_the_cookie_is_replayed() {
    let app = TestApp::spawn().await;
    app.set_password("correct horse battery").await;
    let visitor = TestApp::spawn_client_for(&app);
    let res = visitor.login("correct horse battery").await;
    let session_cookie = res.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();

    visitor.post_form("/logout", &[]).await;

    let replay = TestApp::new_client()
        .get(app.url("/"))
        .header("Cookie", session_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(location(&replay), "/login");
}

#[tokio::test]
async fn password_survives_a_restart() {
    let app = TestApp::spawn().await;
    app.set_password("correct horse battery").await;

    let restarted = app.restart().await;

    assert_eq!(location(&restarted.get("/").await), "/login");
    assert_eq!(
        location(&restarted.login("correct horse battery").await),
        "/"
    );
}

#[tokio::test]
async fn cross_site_form_posts_are_refused() {
    let app = TestApp::spawn().await;
    app.set_password("correct horse battery").await;

    let forged = app
        .client
        .post(app.url("/logout"))
        .header("Origin", "https://evil.example")
        .header("Sec-Fetch-Site", "cross-site")
        .send()
        .await
        .unwrap();

    assert_eq!(forged.status(), 403);
    assert_eq!(app.get("/").await.status(), 200, "still logged in");
}

#[tokio::test]
async fn posts_with_a_foreign_origin_and_no_fetch_metadata_are_refused() {
    let app = TestApp::spawn().await;
    app.set_password("correct horse battery").await;

    let forged = app
        .client
        .post(app.url("/logout"))
        .header("Origin", "https://evil.example")
        .send()
        .await
        .unwrap();

    assert_eq!(forged.status(), 403);
}

#[tokio::test]
async fn sessions_expire_after_thirty_days() {
    let app = TestApp::spawn().await;
    app.set_password("correct horse battery").await;

    app.clock.advance(chrono::Duration::days(29));
    app.app.run_due_work().await.unwrap();
    assert_eq!(app.get("/").await.status(), 200);

    app.clock.advance(chrono::Duration::days(2));
    app.app.run_due_work().await.unwrap();
    assert_eq!(location(&app.get("/").await), "/login");
}
