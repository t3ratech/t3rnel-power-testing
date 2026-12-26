//! Runs the real program against a stand-in for the service, a real Git repository, and scanners that
//! write a known report.

use axum::{extract::State, http::HeaderMap, routing::get, routing::post, Json, Router};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine as _,
};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};
use t3pt_runner::scan::Summary;
use t3rnel_power_testing_core::{ed25519_verify, generate_x25519_keypair};

const X25519_PUBLIC: &str = "302a300506032b656e032100";
const X25519_PRIVATE: &str = "302e020100300506032b656e04220420";

/// What the service was sent, by path, exactly as it arrived.
#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<(String, String, String)>>>);

impl Seen {
    fn add(&self, path: &str, headers: &HeaderMap, body: String) {
        let who = headers.get("authorization").map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
        self.0.lock().unwrap().push((path.into(), who, body));
    }
    fn body(&self, path: &str) -> (String, String) {
        let all = self.0.lock().unwrap();
        let (_, who, body) = all.iter().rfind(|(p, ..)| p == path).unwrap_or_else(|| panic!("nothing sent to {path}"));
        (who.clone(), body.clone())
    }
}

struct Place {
    dir: tempfile::TempDir,
    service: String,
    seen: Seen,
}

fn pem(label: &str, prefix: &str, key: &[u8; 32]) -> String {
    let der = [hex::decode(prefix).unwrap().as_slice(), key].concat();
    format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", STANDARD.encode(der))
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

impl Place {
    /// A repository `acme/shop`, the service, and a project whose recovery key is in `recovery.key`.
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repos/acme/shop");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(dir.path().join("bin")).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("app.py"), "print('hello')\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "first"]);
        let commit = git(&repo, &["rev-parse", "HEAD"]);

        let (secret, public) = generate_x25519_keypair();
        let recovery = json!({ "projectId": "project-1", "privateKeyPem": pem("PRIVATE KEY", X25519_PRIVATE, &secret) });
        std::fs::write(dir.path().join("recovery.key"), URL_SAFE_NO_PAD.encode(recovery.to_string())).unwrap();
        let project_key = pem("PUBLIC KEY", X25519_PUBLIC, &public);

        let seen = Seen::default();
        let job = json!({ "claimed": true, "job": {
            "id": "job-1", "projectId": "project-1", "repoRef": "acme/shop", "commitSha": commit,
            "branch": "main", "projectPublicKeyPem": project_key,
        }});
        let signed_in = json!({ "runToken": "run-token", "projectId": "project-1", "projectPublicKeyPem": project_key });
        let answer = |path: &'static str, reply: Value| {
            post(move |State(seen): State<Seen>, headers: HeaderMap, body: String| async move {
                seen.add(path, &headers, body);
                Json(reply)
            })
        };
        let app = Router::new()
            .route("/v1/runners/register", answer("register", json!({ "runnerId": "runner-1", "runnerToken": "trun_1" })))
            .route("/v1/runners/claim", answer("claim", job))
            .route("/v1/runners/result", answer("result", json!({ "status": "completed", "duplicate": false })))
            .route("/v1/oidc/run-token", answer("sign-in", signed_in))
            .route("/v1/ci/results", answer("ci-result", json!({ "scanId": "scan-1", "duplicate": false })))
            .route(
                "/github-identity",
                get(|State(seen): State<Seen>, headers: HeaderMap, uri: axum::http::Uri| async move {
                    seen.add("github", &headers, uri.query().unwrap_or_default().into());
                    Json(json!({ "value": "github-jwt" }))
                }),
            )
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { dir, service, seen }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn scanner(&self, name: &str, script: &str) {
        let file = self.path("bin").join(name);
        std::fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A scanner that reports one finding in `app.py`, and like Gitleaks ends with exit code 1.
    fn finding_scanner(&self, name: &str, score: &str) {
        self.scanner(
            name,
            &format!(
                r#"for a in "$@"; do
  [ -f "$a/app.py" ] && target=$a
  case "$before" in --output|--report-path) out=$a;; esac
  before=$a
done
[ -n "$target" ] || exit 9
cat > "$out" <<END
{{"version":"2.1.0","runs":[{{"tool":{{"driver":{{"name":"{name} tool"}}}},"results":[{{"ruleId":"rule-{name}","message":{{"text":"found by {name}"}},"properties":{{"security-severity":"{score}"}},"locations":[{{"physicalLocation":{{"artifactLocation":{{"uri":"$target/app.py"}},"region":{{"startLine":1}}}}}}]}}]}}]}}
END
exit 1"#
            ),
        );
    }

    async fn program(&self, args: &[&str], vars: &[(&str, &str)]) -> Output {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_t3pt-runner"))
            .args(args)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.path("bin").display()))
            .env("HOME", self.dir.path())
            .env("T3PT_SERVICE_URL", &self.service)
            .envs(vars.iter().copied())
            .output()
            .await
            .unwrap()
    }

    async fn open(&self, sealed: &str) -> Value {
        assert!(!sealed.contains("app.py") && !sealed.contains("rule-"), "the sealed result is readable");
        std::fs::write(self.path("result.json"), sealed).unwrap();
        let (result, key) = (self.path("result.json"), self.path("recovery.key"));
        let out = self.program(&["open", result.to_str().unwrap(), "--recovery-key", key.to_str().unwrap()], &[]).await;
        serde_json::from_slice(&ok(&out).stdout).unwrap()
    }
}

fn ok(out: &Output) -> &Output {
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn a_registered_runner_takes_a_scan_and_only_the_recovery_key_opens_its_result() {
    let place = Place::new().await;
    place.finding_scanner("trivy", "9.8");
    place.finding_scanner("gitleaks", "5.0");
    let clone_url = format!("{}/{{repo}}", place.path("repos").display());

    ok(&place.program(&["register", "--name", "laptop"], &[("T3PT_API_TOKEN", "api-token")]).await);
    let identity = place.path(".t3pt/runner.json");
    assert_eq!(std::fs::metadata(&identity).unwrap().permissions().mode() & 0o777, 0o600);
    let again = place.program(&["register", "--name", "laptop"], &[("T3PT_API_TOKEN", "api-token")]).await;
    assert!(!again.status.success(), "a second registration must not replace the first identity");

    ok(&place.program(&["run", "--once", "--clone-url", &clone_url], &[]).await);
    let (who, sent) = place.seen.body("result");
    assert_eq!(who, "Bearer trun_1");
    let body: Value = serde_json::from_str(&sent).unwrap();
    let summary: Summary = serde_json::from_value(body["summary"].clone()).unwrap();
    assert_eq!((summary.findings.critical, summary.findings.medium, summary.confirmed), (1, 1, 0));
    assert_eq!(summary.tools, ["trivy", "gitleaks"]);

    // The service signs over the summary as it was sent, so the bytes must match.
    let summary_bytes = serde_json::to_string(&summary).unwrap();
    assert!(sent.contains(&format!("\"summary\":{summary_bytes}")));
    let sealed = body["sealedBundleCiphertext"].as_str().unwrap();
    let registered: Value = serde_json::from_str(&place.seen.body("register").1).unwrap();
    let key = registered["publicKeyPem"].as_str().unwrap().lines().nth(1).unwrap();
    let key: [u8; 32] = STANDARD.decode(key).unwrap()[12..].try_into().unwrap();
    let signature: [u8; 64] = hex::decode(body["signatureHex"].as_str().unwrap()).unwrap().try_into().unwrap();
    assert!(ed25519_verify(&key, format!("job-1:completed:{summary_bytes}:{sealed}").as_bytes(), &signature));

    let report = place.open(sealed).await;
    assert_eq!(report["repository"], "acme/shop");
    assert_eq!(report["findings"][0]["rule_id"], "rule-trivy");
    assert_eq!(report["findings"][0]["location"], "app.py");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scanner_that_breaks_makes_a_failed_scan_and_never_a_clean_one() {
    let place = Place::new().await;
    place.scanner("trivy", "echo 'the database did not download' >&2; exit 3");
    let clone_url = format!("{}/{{repo}}", place.path("repos").display());
    ok(&place.program(&["register", "--name", "laptop"], &[("T3PT_API_TOKEN", "api-token")]).await);
    ok(&place.program(&["run", "--once", "--clone-url", &clone_url], &[]).await);

    let body: Value = serde_json::from_str(&place.seen.body("result").1).unwrap();
    assert_eq!((body["status"].as_str(), body["errorCode"].as_str()), (Some("failed"), Some("SCAN_FAILED")));
    let sealed = body["sealedBundleCiphertext"].as_str().unwrap();
    assert!(!body.to_string().contains("database"), "the reason belongs in the sealed part only");
    let error = place.open(sealed).await["error"].as_str().unwrap().to_string();
    assert!(error.contains("the database did not download"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_github_pipeline_signs_in_without_a_stored_secret_and_can_fail_the_build() {
    let place = Place::new().await;
    place.finding_scanner("semgrep", "8.1");
    let source = place.path("repos/acme/shop");
    let ask = format!("{}/github-identity?api-version=2.0", place.service);
    let vars = [
        ("GITHUB_ACTIONS", "true"),
        ("ACTIONS_ID_TOKEN_REQUEST_URL", ask.as_str()),
        ("ACTIONS_ID_TOKEN_REQUEST_TOKEN", "ask-token"),
        ("GITHUB_REPOSITORY", "acme/shop"),
        ("GITHUB_SHA", "0123456789abcdef0123456789abcdef01234567"),
        ("GITHUB_REF_NAME", "main"),
        ("T3PT_ORGANISATION", "org-1"),
    ];
    let args = ["ci", "--path", source.to_str().unwrap(), "--fail-on"];
    ok(&place.program(&[&args[..], &["critical"]].concat(), &vars).await);
    assert_eq!(place.program(&[&args[..], &["high"]].concat(), &vars).await.status.code(), Some(2));

    let (who, query) = place.seen.body("github");
    assert_eq!(who, "Bearer ask-token");
    assert!(query.contains("audience=https%3A%2F%2Fpower-testing.t3ratech.co.zw%2Forg%2Forg-1"), "{query}");
    let sign_in: Value = serde_json::from_str(&place.seen.body("sign-in").1).unwrap();
    assert_eq!(sign_in, json!({ "provider": "github", "jwt": "github-jwt" }));
    let (who, sent) = place.seen.body("ci-result");
    assert_eq!(who, "Bearer run-token");
    let body: Value = serde_json::from_str(&sent).unwrap();
    assert_eq!((body["status"].as_str(), body["branch"].as_str()), (Some("completed"), Some("main")));
    assert_eq!(place.open(body["sealedResult"].as_str().unwrap()).await["findings"][0]["rule_id"], "rule-semgrep");
}

/// Runs in CI inside the container image, which has the scanners.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs trivy, gitleaks, semgrep and the internet"]
async fn the_real_scanners_find_a_vulnerable_package_a_secret_and_unsafe_code() {
    let place = Place::new().await;
    let source = place.path("repos/acme/shop");
    let (random, _) = generate_x25519_keypair();
    let secret = format!("ghp_{}", &hex::encode(*random)[..36]);
    std::fs::write(source.join("requirements.txt"), "django==1.11.0\n").unwrap();
    std::fs::write(source.join("settings.py"), format!("GITHUB_TOKEN = \"{secret}\"\n")).unwrap();
    std::fs::write(
        source.join("app.py"),
        "import subprocess\nfrom flask import Flask, request\napp = Flask(__name__)\n\n@app.route('/')\ndef run():\n    \
         return subprocess.check_output(request.args.get('c'), shell=True)\n\napp.run(debug=True)\n",
    )
    .unwrap();
    let path = std::env::var("PATH").unwrap();
    let out = place
        .program(
            &["ci", "--path", source.to_str().unwrap()],
            &[
                ("PATH", path.as_str()),
                ("GITLAB_CI", "true"),
                ("T3PT_ID_TOKEN", "jwt"),
                ("CI_PROJECT_PATH", "acme/shop"),
                ("CI_COMMIT_SHA", "0123456789abcdef0123456789abcdef01234567"),
                ("T3PT_ORGANISATION", "org-1"),
            ],
        )
        .await;
    println!("{}{}", String::from_utf8_lossy(&ok(&out).stdout), String::from_utf8_lossy(&out.stderr));
    let body: Value = serde_json::from_str(&place.seen.body("ci-result").1).unwrap();
    let report = place.open(body["sealedResult"].as_str().unwrap()).await;
    assert_eq!(report["summary"]["tools"], json!(["trivy", "gitleaks", "semgrep"]));
    assert!(!report.to_string().contains(&secret), "the report repeats the secret");
    for file in ["requirements.txt", "settings.py", "app.py"] {
        let found = report["findings"].as_array().unwrap().iter().any(|f| f["location"] == file);
        assert!(found, "nothing found in {file}: {report:#}");
    }
}
