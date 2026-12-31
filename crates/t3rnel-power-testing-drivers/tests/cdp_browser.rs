//! The CDP driver against a real headless Chrome: what a snapshot says about a page, and what
//! an action that cannot be done returns.

use std::process::{Child, Command, Stdio};
use std::time::Duration;
use t3rnel_power_testing_drivers::{CdpDriver, DriverAction, SessionSpec, SurfaceDriver};

struct Chrome {
    child: Child,
    port: String,
    _profile: tempfile::TempDir,
}

impl Drop for Chrome {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn chrome() -> Chrome {
    let bin = ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"]
        .iter()
        .find_map(|name| which::which(name).ok())
        .expect("these tests need Chrome or Chromium on PATH");
    let profile = tempfile::tempdir().unwrap();
    // Its own HOME, so a certificate in the person's store is never offered (ISSUE-906).
    let child = Command::new(bin)
        .args(["--headless=new", "--remote-debugging-port=0", "--no-first-run", "--disable-gpu"])
        // Builds run in a container where Chrome's sandbox cannot start; the page is our own markup.
        .arg("--no-sandbox")
        .arg(format!("--user-data-dir={}", profile.path().join("profile").display()))
        .arg("about:blank")
        .env("HOME", profile.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let port_file = profile.path().join("profile/DevToolsActivePort");
    let mut chrome = Chrome { child, port: String::new(), _profile: profile };
    for _ in 0..300 {
        if let Some(port) = std::fs::read_to_string(&port_file).ok().and_then(|text| {
            text.split_once('\n').map(|(port, _)| port.to_string())
        }) {
            chrome.port = port;
            return chrome;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("Chrome did not open its debugging port");
}

async fn page(chrome: &Chrome, body: &str) -> CdpDriver {
    let mut driver = CdpDriver::new();
    let mut spec = SessionSpec::default();
    spec.env.insert("CDP_PORT".into(), chrome.port.clone());
    driver.open(spec).await.unwrap();
    let script = format!("document.body.innerHTML = {}", serde_json::to_string(body).unwrap());
    driver.act(DriverAction::Evaluate { script }).await.unwrap();
    driver
}

#[tokio::test]
async fn a_snapshot_names_controls_as_a_person_would() {
    let chrome = chrome().await;
    let mut driver = page(
        &chrome,
        r##"<a id="logo" href="#"><img alt="Home" width="20" height="20"></a>
        <button id="close"><svg width="20" height="20"><title>Close</title></svg></button>
        <label for="q">Search</label><input id="q" placeholder="e.g. solar">
        <span id="n">More options</span><button id="more" aria-labelledby="n">...</button>
        <label for="size">Size</label><select id="size"><option>Small</option><option>Large</option></select>
        <input id="send" type="submit" value="Send">
        <input id="go" type="image" alt="Go" width="20" height="20">
        <button id="save" title="Ctrl+S">Save</button>
        <a id="bare" href="#"><img alt="" width="20" height="20"></a>
        <div style="visibility: hidden"><button><span>English</span></button></div>"##,
    )
    .await;

    let snapshot = driver.snapshot().await.unwrap();
    let names: Vec<&str> = snapshot.elements.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        ["Home", "Close", "Search", "More options", "Size", "Send", "Go", "Save", "", "English"]
    );
}

#[tokio::test]
async fn a_snapshot_leaves_out_what_was_typed_in_a_password_field() {
    let chrome = chrome().await;
    let mut driver = page(
        &chrome,
        r#"<input type="password" value="hunter2-secret"><input type="text" value="visible">"#,
    )
    .await;

    let snapshot = driver.snapshot().await.unwrap();
    assert_eq!(snapshot.elements[0].value, None);
    assert_eq!(snapshot.elements[1].value.as_deref(), Some("visible"));
}

#[tokio::test]
async fn an_action_on_something_that_is_not_there_fails() {
    let chrome = chrome().await;
    let mut driver = page(&chrome, "<button>Only this</button>").await;

    for action in [
        DriverAction::Click { reference: "nope".into() },
        DriverAction::ClickText { text: "no such words".into() },
        DriverAction::Fill { reference: "nope".into(), value: "x".into() },
        DriverAction::Evaluate { script: "(() => { throw new Error('boom') })()".into() },
    ] {
        let said = format!("{action:?}");
        let outcome = driver.act(action).await;
        assert!(outcome.is_err(), "{said} reported success");
    }
}

#[tokio::test]
async fn a_reference_points_at_one_element_after_the_page_changes() {
    let chrome = chrome().await;
    let mut driver = page(&chrome, "<button id=\"first\">First</button>").await;
    driver.snapshot().await.unwrap();
    driver
        .act(DriverAction::Evaluate {
            script: "for (let i = 0; i < 120; i++) document.body.insertAdjacentHTML('afterbegin', '<button>new</button>')".into(),
        })
        .await
        .unwrap();
    driver.snapshot().await.unwrap();

    let res = driver
        .act(DriverAction::Evaluate {
            script: "document.querySelectorAll('[data-t3pt-ref=\"e0\"]').length".into(),
        })
        .await
        .unwrap();
    assert_eq!(res.notes, ["1"]);
}

#[tokio::test]
async fn a_snapshot_reads_what_the_page_declares_about_itself() {
    let chrome = chrome().await;
    let mut driver = page(&chrome, "<main>Jobs</main>").await;
    let script = r#"document.documentElement.lang = 'sn';
        document.head.innerHTML = '<meta name="Description" content="Jobs near you"><meta property="og:title" content="Jobs">'"#;
    driver.act(DriverAction::Evaluate { script: script.into() }).await.unwrap();

    let head = driver.snapshot().await.unwrap().head.expect("the driver can read the head");
    assert_eq!(head.lang, "sn");
    assert_eq!(head.description.as_deref(), Some("Jobs near you"));
    assert_eq!(head.og_title.as_deref(), Some("Jobs"));
    assert_eq!(head.og_description, None);
    assert_eq!(head.canonical, None);
}
