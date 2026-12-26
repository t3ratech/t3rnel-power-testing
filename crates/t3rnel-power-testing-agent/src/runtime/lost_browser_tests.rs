use super::*;
use t3rnel_power_testing_gateway::{
    ActResult, Capabilities, DriverError, SessionSpec, SurfaceDriver,
};

/// A page whose browser goes away when `gone` is set.
struct Page {
    gone: Arc<AtomicBool>,
}
#[async_trait]
impl SurfaceDriver for Page {
    fn name(&self) -> &'static str {
        "fake"
    }
    async fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    async fn open(&mut self, _: SessionSpec) -> Result<(), DriverError> {
        Ok(())
    }
    async fn snapshot(&mut self) -> Result<Snapshot, DriverError> {
        Err(DriverError::Tool("unused".into()))
    }
    async fn act(&mut self, action: DriverAction) -> Result<ActResult, DriverError> {
        if self.gone.load(Ordering::Relaxed) {
            return Err(DriverError::Transport("Broken pipe (os error 32)".into()));
        }
        match action {
            DriverAction::Click { .. } => Err(DriverError::Tool("no such element".into())),
            _ => Ok(ActResult { ok: true, error: None, snapshot: None, screenshot_png: None, notes: vec![] }),
        }
    }
    async fn close(&mut self) -> Result<(), DriverError> {
        Ok(())
    }
}

#[tokio::test]
async fn a_lost_browser_is_never_recorded_as_a_fault_of_the_site() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL")) else {
        return;
    };
    let st = Store::connect(&url).await.unwrap();
    let project = store::projects::create(&st, "lost-browser", "live", &store::ProjectConfig::default()).await.unwrap().id;
    let new_run = store::NewRun { project_id: project, name: "lost".into(), max_cycles: 1, config: json!({}) };
    let run = store::runs::create(&st, &new_run).await.unwrap().id;
    let surface: Surface = serde_json::from_value(json!({
        "id": SurfaceId::new(), "project_id": project, "kind": SurfaceKind::WebConsumer, "name": "app",
        "base": "http://127.0.0.1:9/", "env": EnvironmentTag::Local, "created_at": chrono::Utc::now(),
    }))
    .unwrap();
    store::misc::upsert_surface(&st, &surface).await.unwrap();
    let claims: Vec<Claim> = ["first", "second"]
        .iter()
        .map(|t| Claim::new(project, *t, ClaimSource::Operator { note: String::new() }, None, vec![]))
        .collect();
    for c in &claims {
        store::claims::upsert(&st, c).await.unwrap();
    }

    let inbox = Arc::new(t3rnel_power_testing_host::tier0::DbInbox { store: st.clone() });
    let scope = vec!["http://127.0.0.1:9/*".into()];
    let gateway = ExecutorDeps::build_project_gateway(st.clone(), inbox.clone(), project, scope, vec![], None, vec![]);
    let gone = Arc::new(AtomicBool::new(false));
    let spec = SessionSpec { start_url: surface.base.clone(), ..Default::default() };
    let page = Box::new(Page { gone: gone.clone() });
    let handle = GatewayDriverHandle::open(gateway.clone(), &surface, run, AgentRole::Actor, page, spec).await.unwrap();
    let agent = RuntimeExecutor::new(ExecutorDeps {
        store: st.clone(),
        bus: Bus::new(st.clone()),
        run_id: run,
        task_id: None,
        context_id: None,
        cycle: 1,
        agent: AgentRole::Actor,
        drivers: Arc::new(tokio::sync::RwLock::new(HashMap::from([(surface.id, Arc::new(handle))]))),
        http: GatewayHttpClient::new(gateway.clone(), EnvironmentTag::Local),
        inbox,
        project_id: project,
        gateway: Some(gateway),
        master_key: None,
    })
    .with_default_surface(Some(surface.id))
    .with_assigned_claims(claims.iter().map(|c| c.id).collect());

    let stored = async |c: &Claim| store::claims::get(&st, c.id).await.unwrap().unwrap().verdict;
    let verdict_with = async |c: &Claim, verdict: &str, evidence: Value| {
        let args = json!({"claim_id": c.id, "verdict": verdict, "reason": "seen", "evidence": evidence});
        agent.execute(names::EMIT_CLAIM_VERDICT, args).await
    };
    let verdict = async |c: &Claim, verdict: &str| verdict_with(c, verdict, json!(["E1"])).await;
    let finding = json!({
        "title": "The jobs link does nothing", "expected": "the jobs page opens",
        "actual": "Broken pipe while clicking the link", "repro": ["open the start page", "click Jobs"],
    });

    // A click the page refused is no lost browser: the work goes on.
    let opened = agent.execute(names::NAV, json!({"url": "http://127.0.0.1:9/"})).await.unwrap();
    assert_eq!(opened["evidence"], "E1");
    agent.execute(names::CLICK, json!({"ref": "e1"})).await.unwrap_err();
    assert!(!agent.browser_lost());

    // A pass names calls of this task, and its reason is its own.
    for (evidence, why) in [(json!([]), "NOT VERIFIED"), (json!(["E2"]), "there are 1"), (json!(["x"]), "`x`")] {
        let refused = verdict_with(&claims[0], "verified", evidence).await.unwrap_err();
        assert!(refused.contains(why), "{refused}");
    }
    assert_eq!(stored(&claims[0]).await, ClaimVerdict::NotYetTested);
    verdict(&claims[0], "verified").await.unwrap();
    let passed = store::claims::get(&st, claims[0].id).await.unwrap().unwrap();
    assert_eq!(passed.covered_by, ["E1 nav http://127.0.0.1:9/"]);
    let copied = verdict(&claims[1], "verified").await.unwrap_err();
    assert!(copied.contains("word for word") && copied.contains("first"), "{copied}");

    gone.store(true, Ordering::Relaxed);
    agent.execute(names::CLICK, json!({"ref": "e1"})).await.unwrap_err();
    for v in ["untestable", "violated", "verified"] {
        assert_eq!(verdict(&claims[1], v).await.unwrap_err(), BROWSER_LOST);
    }
    assert_eq!(agent.execute(names::EMIT_FINDING, finding.clone()).await.unwrap_err(), BROWSER_LOST);
    assert_eq!(stored(&claims[0]).await, ClaimVerdict::Verified);
    assert_eq!(stored(&claims[1]).await, ClaimVerdict::NotYetTested);
    assert!(store::findings::for_project(&st, project, None).await.unwrap().is_empty());
    assert_eq!(agent.unfinished_scenarios().await, None, "the agent may stop");

    // The browser answers again: so does the agent's word count again.
    gone.store(false, Ordering::Relaxed);
    agent.execute(names::NAV, json!({"url": "http://127.0.0.1:9/"})).await.unwrap();
    agent.execute(names::EMIT_FINDING, finding).await.unwrap();
    let mut stored = store::findings::for_project(&st, project, None).await.unwrap();
    assert_eq!(stored.len(), 1);

    // A scanner that reports a judged finding again changes neither its status nor its severity.
    let mut judged = stored.remove(0);
    judged.status = FindingStatus::Confirmed;
    judged.severity = Severity::Critical;
    store::findings::upsert(&st, &judged).await.unwrap();
    let scanned = Finding {
        id: FindingId::new(),
        status: FindingStatus::Candidate,
        severity: Severity::Low,
        source: "scanner:x".into(),
        ..judged.clone()
    };
    let seen = agent.record_finding(&scanned).await.unwrap();
    assert_eq!(seen, json!({"finding_id": judged.id, "deduplicated": true, "reopened": false}));
    let kept = store::findings::get(&st, judged.id).await.unwrap().unwrap();
    assert_eq!((kept.status, kept.severity), (FindingStatus::Confirmed, Severity::Critical));

    // The tracker test sweeps every finding of this shared database.
    sqlx::query("DELETE FROM findings WHERE project_id=$1").bind(project).execute(st.pool()).await.unwrap();
}
