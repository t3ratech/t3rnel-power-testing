//! Repo code index: routes, symbols, permission checks, suspect secret literals.

use anyhow::Result;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexedFile {
    pub path: String,
    pub lang: String,
    pub routes: Vec<Route>,
    pub symbols: Vec<Symbol>,
    pub permissions: Vec<String>,
    pub secrets_suspect: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Route {
    pub method: String,
    pub path: String,
    pub loc: String,
    #[serde(default)]
    pub auth: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Symbol {
    pub name: String,
    pub kind: String,
    pub loc: String,
}

#[derive(Debug, Default)]
pub struct CodeIndex {
    pub root: PathBuf,
    pub files: Vec<IndexedFile>,
    pub route_map: BTreeMap<String, Vec<String>>,
}

const CODE_EXTS: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "py", "go", "java", "kt", "rb", "php",
    "cs", "swift", "dart", "vue", "svelte",
];

const SKIP_DIRS: &[&str] = &[
    "node_modules", "target", "dist", "build", ".git", "vendor", "__pycache__",
    ".next", ".nuxt", "coverage", ".turbo", "out",
];

impl CodeIndex {
    pub fn scan(root: &Path, max_files: usize) -> Result<Self> {
        let mut idx = CodeIndex {
            root: root.to_path_buf(),
            files: vec![],
            route_map: BTreeMap::new(),
        };
        let mut count = 0usize;
        for entry in WalkDir::new(root).into_iter().filter_map(|e| e.ok()) {
            if count >= max_files {
                break;
            }
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if path
                .components()
                .any(|c| SKIP_DIRS.contains(&c.as_os_str().to_string_lossy().as_ref()))
            {
                continue;
            }
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !CODE_EXTS.contains(&ext) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(path) else {
                continue;
            };
            if text.len() > 512 * 1024 {
                continue;
            }
            count += 1;
            let rel = path.strip_prefix(root).unwrap_or(path).to_string_lossy().to_string();
            let lang = lang_for(ext);
            let routes = extract_routes(&text, &rel);
            let symbols = extract_symbols(&text, &rel, lang);
            let permissions = extract_permissions(&text);
            let secrets_suspect = scan_secrets(&text);
            for r in &routes {
                idx.route_map
                    .entry(format!("{} {}", r.method, r.path))
                    .or_default()
                    .push(r.loc.clone());
            }
            idx.files.push(IndexedFile {
                path: rel,
                lang: lang.into(),
                routes,
                symbols,
                permissions,
                secrets_suspect,
            });
        }
        Ok(idx)
    }

    pub fn find_routes(&self, path_substr: &str) -> Vec<&Route> {
        self.files
            .iter()
            .flat_map(|f| f.routes.iter())
            .filter(|r| r.path.contains(path_substr))
            .collect()
    }

    pub fn symbols_in(&self, path: &str) -> Vec<&Symbol> {
        self.files
            .iter()
            .find(|f| f.path == path)
            .map(|f| f.symbols.iter().collect())
            .unwrap_or_default()
    }
}

fn lang_for(ext: &str) -> &'static str {
    match ext {
        "rs" => "rust",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" => "javascript",
        "py" => "python",
        "go" => "go",
        "java" => "java",
        "kt" => "kotlin",
        "rb" => "ruby",
        "php" => "php",
        "cs" => "csharp",
        "swift" => "swift",
        "dart" => "dart",
        "vue" => "vue",
        "svelte" => "svelte",
        _ => "other",
    }
}

fn route_regexes() -> &'static (Regex, Regex, Regex, Regex) {
    static RE: OnceLock<(Regex, Regex, Regex, Regex)> = OnceLock::new();
    RE.get_or_init(|| {
        (
            Regex::new(r#"(?:app|router|server|fastify|next)\.(get|post|put|patch|delete|all)\s*\(\s*['"`]([^'"`]+)['"`]"#).unwrap(),
            Regex::new(r#"@(?:app|router|api|bp)\.(route|get|post|put|patch|delete)\s*\(\s*['"]([^'"]+)['"]"#).unwrap(),
            Regex::new(r#"\.route\s*\(\s*"([^"]+)"\s*,\s*(?:get|post|put|patch|delete|any)"#).unwrap(),
            Regex::new(r#"\.(GET|POST|PUT|PATCH|DELETE|Any)\s*\(\s*"([^"]+)""#).unwrap(),
        )
    })
}

fn extract_routes(text: &str, file: &str) -> Vec<Route> {
    let mut routes = Vec::new();
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let line_of = |pos: usize| -> usize { line_starts.partition_point(|&s| s <= pos) };
    let (js_re, py_re, rust_re, go_re) = route_regexes();

    for m in js_re.captures_iter(text) {
        let start = m.get(0).map(|x| x.start()).unwrap_or(0);
        // `@app.post("/x")` is a Python decorator; the decorator pattern below owns it.
        if text[..start].ends_with('@') {
            continue;
        }
        routes.push(Route {
            method: m[1].to_uppercase(),
            path: m[2].to_string(),
            loc: format!("{}:{}", file, line_of(start)),
            auth: detect_auth_near(text, start),
        });
    }
    for m in py_re.captures_iter(text) {
        let start = m.get(0).map(|x| x.start()).unwrap_or(0);
        let raw_method = m.get(1).map(|x| x.as_str()).unwrap_or("route").to_uppercase();
        let method = if raw_method == "ROUTE" { "*".into() } else { raw_method };
        routes.push(Route {
            method,
            path: m[2].to_string(),
            loc: format!("{}:{}", file, line_of(start)),
            auth: detect_auth_near(text, start),
        });
    }
    for m in rust_re.captures_iter(text) {
        let start = m.get(0).map(|x| x.start()).unwrap_or(0);
        routes.push(Route {
            method: "*".into(),
            path: m[1].to_string(),
            loc: format!("{}:{}", file, line_of(start)),
            auth: detect_auth_near(text, start),
        });
    }
    for m in go_re.captures_iter(text) {
        let start = m.get(0).map(|x| x.start()).unwrap_or(0);
        routes.push(Route {
            method: m[1].to_uppercase(),
            path: m[2].to_string(),
            loc: format!("{}:{}", file, line_of(start)),
            auth: detect_auth_near(text, start),
        });
    }
    routes
}

fn detect_auth_near(text: &str, pos: usize) -> Option<String> {
    let mut start = pos.saturating_sub(400);
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    let window = &text[start..pos];
    for pat in [
        "requireAuth",
        "authenticate",
        "authMiddleware",
        "jwt",
        "permission",
        "authorize",
        "login_required",
        "IsAuthenticated",
        "protected",
    ] {
        if window.contains(pat) {
            return Some(pat.to_string());
        }
    }
    None
}

fn extract_symbols(text: &str, file: &str, lang: &str) -> Vec<Symbol> {
    let mut out = Vec::new();
    let patterns: &[(&str, &str)] = match lang {
        "rust" => &[
            (r"(?:pub\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)", "fn"),
            (r"(?:pub\s+)?struct\s+([A-Za-z_][A-Za-z0-9_]*)", "struct"),
            (r"(?:pub\s+)?enum\s+([A-Za-z_][A-Za-z0-9_]*)", "enum"),
            (r"(?:pub\s+)?trait\s+([A-Za-z_][A-Za-z0-9_]*)", "trait"),
        ],
        "typescript" | "javascript" => &[
            (r"function\s+([A-Za-z_$][A-Za-z0-9_$]*)", "fn"),
            (r"(?:const|let|var)\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*=\s*(?:async\s*)?\(", "fn"),
            (r"class\s+([A-Za-z_$][A-Za-z0-9_$]*)", "class"),
            (r"interface\s+([A-Za-z_$][A-Za-z0-9_$]*)", "interface"),
            (r"type\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*=", "type"),
        ],
        "python" => &[
            (r"def\s+([A-Za-z_][A-Za-z0-9_]*)", "fn"),
            (r"class\s+([A-Za-z_][A-Za-z0-9_]*)", "class"),
        ],
        "go" => &[
            (r"func\s+(?:\([^)]*\)\s*)?([A-Za-z_][A-Za-z0-9_]*)\s*\(", "fn"),
            (r"type\s+([A-Za-z_][A-Za-z0-9_]*)\s+(?:struct|interface)", "type"),
        ],
        _ => &[],
    };
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    for (pat, kind) in patterns {
        if let Ok(re) = Regex::new(pat) {
            for cap in re.captures_iter(text) {
                if let Some(name) = cap.get(1) {
                    let pos = cap.get(0).map(|m| m.start()).unwrap_or(0);
                    let line = line_starts.partition_point(|&s| s <= pos);
                    out.push(Symbol {
                        name: name.as_str().to_string(),
                        kind: (*kind).to_string(),
                        loc: format!("{}:{}", file, line),
                    });
                }
            }
        }
    }
    out.truncate(500);
    out
}

fn permission_regexes() -> &'static [Regex] {
    static RE: OnceLock<Vec<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        [
            r#"permission[s]?['"]?\s*[:=]\s*['"]([a-z_:.\-]+)"#,
            r#"requirePermission[s]?\s*\(\s*['"]([a-z_:.\-]+)"#,
            r#"hasRole[s]?\s*\(\s*['"]([a-z_]+)"#,
            r#"roles?\s*[:=]\s*\[[^\]]*['"]([a-z_]+)"#,
        ]
        .iter()
        .filter_map(|p| Regex::new(p).ok())
        .collect()
    })
}

fn extract_permissions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for re in permission_regexes() {
        for cap in re.captures_iter(text) {
            if let Some(m) = cap.get(1) {
                out.push(m.as_str().to_string());
            }
        }
    }
    out.sort();
    out.dedup();
    out.truncate(100);
    out
}

fn secret_regexes() -> &'static [Regex] {
    static RE: OnceLock<Vec<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        [
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----",
            r"(?i)(api[_-]?key|secret|password|token)\s*[:=]\s*['\x22][^'\x22]{16,}['\x22]",
        ]
        .iter()
        .filter_map(|p| Regex::new(p).ok())
        .collect()
    })
}

fn scan_secrets(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for re in secret_regexes() {
        for m in re.find_iter(text) {
            let prefix: String = m.as_str().chars().take(16).collect();
            out.push(format!("{}...", prefix));
        }
    }
    out.truncate(50);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_routes_auth_symbols_permissions_and_suspect_secrets() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(dir.path().join("target/debug")).unwrap();

        std::fs::write(
            dir.path().join("src/server.ts"),
            r#"
import { requireAuth } from './auth';
export function listUsers(req, res) {
    requirePermission('users:read');
    const api_key = "sk_live_0123456789abcdef0123";
    return res.json([]);
}
app.get('/api/users', requireAuth, listUsers);
"#,
        )
        .unwrap();

        std::fs::write(
            dir.path().join("src/routes.py"),
            r#"
@login_required
@app.post("/api/orders")
def create_order():
    return {"ok": True}
"#,
        )
        .unwrap();

        std::fs::write(
            dir.path().join("src/api.rs"),
            r#"
pub async fn get_health() {}
pub fn build() {
    Router::new().route("/healthz", get(get_health));
}
"#,
        )
        .unwrap();

        std::fs::write(
            dir.path().join("src/main.go"),
            r#"
func createItem() {}
func register(r *gin.Engine) {
    r.POST("/items", createItem)
}
"#,
        )
        .unwrap();

        std::fs::write(
            dir.path().join("node_modules/pkg/index.js"),
            "app.get('/should-be-skipped', () => {});",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("target/debug/gen.rs"),
            r#"Router::new().route("/skipped-rust", get(x));"#,
        )
        .unwrap();

        let idx = CodeIndex::scan(dir.path(), 50).expect("scan repo");
        assert_eq!(idx.files.len(), 4);
        assert!(idx.find_routes("should-be-skipped").is_empty());
        assert!(idx.find_routes("skipped-rust").is_empty());

        let ts_routes = idx.find_routes("/api/users");
        assert_eq!(ts_routes.len(), 1);
        assert_eq!(ts_routes[0].method, "GET");
        assert_eq!(ts_routes[0].auth.as_deref(), Some("requireAuth"));

        let py_routes = idx.find_routes("/api/orders");
        assert_eq!(py_routes.len(), 1);
        assert_eq!(py_routes[0].method, "POST");
        assert_eq!(py_routes[0].auth.as_deref(), Some("login_required"));

        assert_eq!(idx.find_routes("/healthz").len(), 1);
        assert_eq!(idx.find_routes("/items").len(), 1);

        let ts_file = idx.files.iter().find(|f| f.path.ends_with("server.ts")).unwrap();
        assert!(ts_file.permissions.contains(&"users:read".to_string()));
        assert!(!ts_file.secrets_suspect.is_empty());
        assert!(idx.symbols_in(&ts_file.path).iter().any(|s| s.name == "listUsers"));
    }
}
