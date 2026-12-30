//! What Chrome told us while one page loaded.

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

#[derive(Debug, Clone, Default)]
pub struct Request {
    pub url: String,
    /// The address it was asked for with, before any redirect.
    pub asked: String,
    pub method: String,
    /// Chrome's word for what is loaded: Document, Script, Stylesheet, Image, Font, XHR, Fetch, Media and others.
    pub kind: String,
    pub status: u16,
    pub mime: String,
    /// Chrome's network error, such as `net::ERR_CONNECTION_REFUSED`.
    pub failed: Option<String>,
    /// We stopped it ourselves; that is never the site's fault.
    pub ours: bool,
    /// Bytes that crossed the network.
    pub bytes: u64,
    /// Bytes after unpacking.
    pub unpacked: u64,
    pub done: bool,
    pub headers: HashMap<String, String>,
    pub id: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Certificate {
    pub subject: String,
    pub issuer: String,
    /// Seconds since 1970.
    pub from: f64,
    pub to: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScriptError {
    pub message: String,
    pub file: String,
    pub line: u64,
    pub column: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mixed {
    pub url: String,
    pub kind: String,
    pub blocked: bool,
}

#[derive(Debug, Default)]
pub struct LoadLog {
    pub session: String,
    pub main_frame: String,
    pub requests: Vec<Request>,
    index: HashMap<String, usize>,
    /// The last answer for the page itself.
    pub main: Option<usize>,
    pub certificate: Option<Certificate>,
    pub errors: Vec<ScriptError>,
    pub mixed: Vec<Mixed>,
    /// Script contexts that belong to the page itself and not to a frame inside it.
    own_contexts: Vec<u64>,
    pub loaded: bool,
    pub crashed: bool,
    /// A connection went to an address that is not public, whatever its name had promised.
    pub went_inside: bool,
    /// Where the page tried to take the visitor by itself.
    pub sent_away_to: Option<String>,
    pub main_requests: usize,
    ours: HashSet<String>,
    open: usize,
    quiet_since: Option<Instant>,
}

impl LoadLog {
    pub fn new(session: &str, main_frame: &str) -> Self {
        Self {
            session: session.into(),
            main_frame: main_frame.into(),
            quiet_since: Some(Instant::now()),
            ..Self::default()
        }
    }

    pub fn main(&self) -> Option<&Request> {
        self.main.map(|i| &self.requests[i])
    }

    /// How long nothing has been loading.
    pub fn quiet_for(&self) -> std::time::Duration {
        self.quiet_since.map(|t| t.elapsed()).unwrap_or_default()
    }

    pub fn mark_ours(&mut self, network_id: &str, url: &str) {
        if let Some(r) = self.request(network_id) {
            r.ours = true;
        }
        self.ours.insert(url.split('#').next().unwrap_or(url).to_string());
    }

    /// Every request, with the ones we stopped marked, whichever way Chrome told us about them.
    pub fn all_requests(&self) -> Vec<Request> {
        let ours = |r: &Request| r.ours || self.ours.contains(&r.url) || self.ours.contains(&r.asked);
        self.requests.iter().map(|r| Request { ours: ours(r), ..r.clone() }).collect()
    }

    fn request(&mut self, id: &str) -> Option<&mut Request> {
        self.index.get(id).map(|i| &mut self.requests[*i])
    }

    fn finished(&mut self, id: &str) -> Option<&mut Request> {
        let i = *self.index.get(id)?;
        if !std::mem::replace(&mut self.requests[i].done, true) {
            self.open = self.open.saturating_sub(1);
            if self.open == 0 {
                self.quiet_since = Some(Instant::now());
            }
        }
        Some(&mut self.requests[i])
    }

    /// `own` is false for events from a frame of another site or a worker.
    pub fn take(&mut self, method: &str, p: &Value, own: bool, ip_allowed: impl Fn(&str) -> bool) {
        match method {
            "Network.requestWillBeSent" => self.request_sent(p, own),
            "Network.responseReceived" => self.response(p, own, ip_allowed),
            "Network.dataReceived" => {
                let n = p["dataLength"].as_u64().unwrap_or(0);
                if let Some(r) = self.request(text(p, "requestId")) {
                    r.unpacked += n;
                }
            }
            "Network.loadingFinished" => {
                let bytes = p["encodedDataLength"].as_f64().unwrap_or(0.0).max(0.0) as u64;
                if let Some(r) = self.finished(text(p, "requestId")) {
                    r.bytes = bytes;
                }
            }
            "Network.loadingFailed" => {
                let why = text(p, "errorText").to_string();
                let given_up = p["canceled"].as_bool().unwrap_or(false);
                if let Some(r) = self.finished(text(p, "requestId")) {
                    if !given_up {
                        r.failed = Some(why);
                    } else if r.status == 0 {
                        r.ours = true;
                    }
                }
            }
            "Page.loadEventFired" if own => self.loaded = true,
            "Inspector.targetCrashed" => self.crashed = self.crashed || own,
            "Runtime.executionContextCreated" if own => {
                let aux = &p["context"]["auxData"];
                if aux["isDefault"] == true && aux["frameId"] == self.main_frame.as_str() {
                    self.own_contexts.push(p["context"]["id"].as_u64().unwrap_or(0));
                }
            }
            "Runtime.exceptionThrown" if own => self.exception(&p["exceptionDetails"]),
            "Audits.issueAdded" if own => self.issue(&p["issue"]),
            _ => {}
        }
    }

    fn request_sent(&mut self, p: &Value, own: bool) {
        let id = text(p, "requestId").to_string();
        let kind = text(p, "type").to_string();
        let is_main = own && kind == "Document" && p["frameId"] == self.main_frame.as_str();
        let url = text(&p["request"], "url").to_string();
        let request = Request {
            asked: url.clone(),
            url,
            method: text(&p["request"], "method").to_string(),
            kind,
            id: id.clone(),
            ..Request::default()
        };
        let i = match self.index.get(&id) {
            // A redirect keeps its number; only where it ends counts.
            Some(i) => {
                let before = &self.requests[*i];
                self.requests[*i] = Request { done: before.done, asked: before.asked.clone(), ..request };
                *i
            }
            None => {
                self.requests.push(request);
                self.open += 1;
                self.quiet_since = None;
                self.index.insert(id, self.requests.len() - 1);
                self.requests.len() - 1
            }
        };
        if is_main {
            self.main = Some(i);
        }
    }

    fn response(&mut self, p: &Value, own: bool, ip_allowed: impl Fn(&str) -> bool) {
        let r = &p["response"];
        let from_memory = r["fromDiskCache"] == true || r["fromPrefetchCache"] == true;
        if let Some(ip) = r["remoteIPAddress"].as_str().filter(|ip| !ip.is_empty() && !from_memory) {
            self.went_inside = self.went_inside || !ip_allowed(ip);
        }
        let id = text(p, "requestId");
        let is_main = own && self.main.is_some_and(|i| self.requests[i].id == id);
        let Some(request) = self.request(id) else { return };
        request.status = r["status"].as_u64().unwrap_or(0) as u16;
        request.mime = text(r, "mimeType").to_string();
        if !is_main {
            return;
        }
        if let Some(headers) = r["headers"].as_object() {
            request.headers = headers
                .iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), v.as_str().unwrap_or("").to_string()))
                .collect();
        }
        let s = &r["securityDetails"];
        self.certificate = s.is_object().then(|| Certificate {
            subject: text(s, "subjectName").to_string(),
            issuer: text(s, "issuer").to_string(),
            from: s["validFrom"].as_f64().unwrap_or(0.0),
            to: s["validTo"].as_f64().unwrap_or(0.0),
        });
    }

    fn exception(&mut self, d: &Value) {
        let context = d["executionContextId"].as_u64().unwrap_or(0);
        if !self.own_contexts.contains(&context) || self.errors.len() >= 100 {
            return;
        }
        // The first line of the description is the error; the rest is the stack.
        let described = d["exception"]["description"].as_str().and_then(|s| s.lines().next());
        let message = described
            .or_else(|| d["exception"]["value"].as_str())
            .unwrap_or_else(|| d["text"].as_str().unwrap_or(""));
        let top = &d["stackTrace"]["callFrames"][0];
        let file = d["url"].as_str().filter(|u| !u.is_empty()).or_else(|| top["url"].as_str()).unwrap_or("");
        let (line, column) = match top["lineNumber"].as_u64() {
            Some(line) if top["url"] == file => (line, top["columnNumber"].as_u64().unwrap_or(0)),
            _ => (d["lineNumber"].as_u64().unwrap_or(0), d["columnNumber"].as_u64().unwrap_or(0)),
        };
        self.errors.push(ScriptError {
            message: crate::text::cap(message, 400),
            file: file.to_string(),
            line: line + 1,
            column: column + 1,
        });
    }

    fn issue(&mut self, issue: &Value) {
        let d = &issue["details"]["mixedContentIssueDetails"];
        // What Chrome quietly upgraded to https worked, so nobody has a problem.
        if issue["code"] != "MixedContentIssue" || d["resolutionStatus"] == "MixedContentAutomaticallyUpgraded" {
            return;
        }
        let mixed = Mixed {
            url: text(d, "insecureURL").to_string(),
            kind: text(d, "resourceType").to_string(),
            blocked: d["resolutionStatus"] == "MixedContentBlocked",
        };
        if !self.mixed.contains(&mixed) && self.mixed.len() < 100 {
            self.mixed.push(mixed);
        }
    }
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn log() -> LoadLog {
        LoadLog::new("s", "F")
    }

    fn send(log: &mut LoadLog, id: &str, url: &str, kind: &str) {
        let p = json!({"requestId": id, "type": kind, "frameId": "F", "request": {"url": url, "method": "GET"}});
        log.take("Network.requestWillBeSent", &p, true, |_| true);
    }

    fn answer(log: &mut LoadLog, id: &str, status: u16, ip: &str) {
        let p = json!({"requestId": id, "response": {"status": status, "mimeType": "text/html", "remoteIPAddress": ip,
            "headers": {"X-Frame-Options": "DENY"}}});
        log.take("Network.responseReceived", &p, true, |ip| ip != "10.0.0.1");
    }

    #[test]
    fn a_redirect_counts_once_and_the_last_answer_is_the_page() {
        let mut l = log();
        send(&mut l, "1", "http://e.com/", "Document");
        send(&mut l, "1", "https://e.com/", "Document");
        answer(&mut l, "1", 200, "1.1.1.1");
        assert_eq!(l.requests.len(), 1);
        let main = l.main().unwrap();
        assert_eq!((main.url.as_str(), main.status), ("https://e.com/", 200));
        assert_eq!(main.headers["x-frame-options"], "DENY");
        assert!(!l.went_inside && l.quiet_since.is_none());
        l.take("Network.loadingFinished", &json!({"requestId": "1", "encodedDataLength": 10.0}), true, |_| true);
        assert!(l.quiet_since.is_some() && l.requests[0].bytes == 10);
    }

    #[test]
    fn a_connection_that_ended_up_inside_is_noticed() {
        let mut l = log();
        send(&mut l, "1", "http://rebind.example/x.js", "Script");
        answer(&mut l, "1", 200, "10.0.0.1");
        assert!(l.went_inside);
    }

    #[test]
    fn only_errors_of_the_page_itself_count_and_they_carry_file_and_line() {
        let mut l = log();
        for (id, frame) in [(1, "F"), (2, "ADVERT")] {
            let p = json!({"context": {"id": id, "auxData": {"isDefault": true, "frameId": frame}}});
            l.take("Runtime.executionContextCreated", &p, true, |_| true);
        }
        for context in [1, 2] {
            let p = json!({"exceptionDetails": {"executionContextId": context, "text": "Uncaught", "url": "https://e.com/app.js",
                "lineNumber": 11, "columnNumber": 4, "exception": {"description": "TypeError: x is null\n    at a.js"}}});
            l.take("Runtime.exceptionThrown", &p, true, |_| true);
        }
        assert_eq!(l.errors, [ScriptError {
            message: "TypeError: x is null".into(), file: "https://e.com/app.js".into(), line: 12, column: 5,
        }]);
    }

    #[test]
    fn mixed_content_that_chrome_repaired_is_not_kept() {
        let mut l = log();
        for status in ["MixedContentAutomaticallyUpgraded", "MixedContentBlocked"] {
            let p = json!({"issue": {"code": "MixedContentIssue", "details": {"mixedContentIssueDetails":
                {"insecureURL": "http://e.com/a.js", "resourceType": "Script", "resolutionStatus": status}}}});
            l.take("Audits.issueAdded", &p, true, |_| true);
        }
        assert_eq!(l.mixed.len(), 1);
        assert!(l.mixed[0].blocked);
    }
}
