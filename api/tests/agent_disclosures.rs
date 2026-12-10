use super::*;
use crate::test_http::raw_call;

const OLD: &str = "/api/v1/account/agent-disclosures/a8733106-4200-4c69-84a8-123456789012";
const NEW: &str = "/api/v1/threads";

fn post() -> Value {
    json!({"ownerType":"personal","visibility":"private","title":"A review","body":"A review of the bounded lemma."})
}
fn roster() -> Value {
    json!({"agents":[{"tool":"first tool","model":"fixture-v1","role":"construct lemma"},{"tool":"second tool","model":"fixture-v2","role":"check boundary"}]})
}

#[tokio::test]
async fn agent_disclosure_model_and_field_boundaries() {
    let app = Application::new(defaults(), &settings()).await.unwrap();
    let user = browser(&app, "alice", None);
    for name in [
        "unknown",
        " UnKnOwN ",
        "UNKNow",
        "未知",
        "未知模型",
        "N/A",
        "?",
    ] {
        let mut input = post();
        input["agentDisclosure"] = roster();
        input["agentDisclosure"]["agents"][1]["model"] = json!(name);
        let (status, _, error) = raw_call(&app, M::POST, NEW, user.clone(), input).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["error"], "agent_disclosure_real_model_required");
    }
    for (field, value, code) in [
        ("tool", "工".repeat(33), "agent_disclosure_invalid_tool"),
        (
            "model",
            "x".repeat(65),
            "agent_disclosure_real_model_required",
        ),
        ("role", "事".repeat(81), "agent_disclosure_invalid_role"),
    ] {
        let mut input = post();
        input["agentDisclosure"] = roster();
        input["agentDisclosure"]["agents"][0][field] = json!(value);
        let (status, headers, error) = raw_call(&app, M::POST, NEW, user.clone(), input).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!headers.contains_key("x-agent-disclosure-id"));
        assert_eq!(error["error"], code);
    }
    for (base, field) in [
        ("", "title"),
        ("", "body"),
        ("/agentDisclosure/agents/1", "tool"),
        ("/agentDisclosure/agents/1", "model"),
        ("/agentDisclosure/agents/1", "role"),
    ] {
        let mut request = post();
        if !base.is_empty() {
            request["agentDisclosure"] = roster();
        }
        let path = format!("{base}/{field}");
        *request.pointer_mut(&path).unwrap() = json!("\\(x\\)");
        let (status, _, error) = raw_call(&app, M::POST, NEW, user.clone(), request).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        assert_eq!(error["error"], "formula_in_plain_text");
        assert_eq!(error["path"], path);
    }
    expect(&app, M::PUT, OLD, &user, roster(), 405).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn agent_disclosure_bound_to_original_submission_and_private() {
    let (settings, db) = mongo_fixture().await;
    let app = Application::new(defaults(), &settings).await.unwrap();
    let alice = browser(&app, "alice", None);
    let bob = browser(&app, "bob", None);
    let (status, headers, plain) = raw_call(&app, M::POST, NEW, alice.clone(), post()).await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(plain["thread"]["id"].is_string());
    assert!(!headers.contains_key("x-agent-disclosure-id"));
    let mut input = post();
    input["agentDisclosure"] = roster();
    let started = std::time::Instant::now();
    let posts = futures_util::future::join_all(
        (0..8).map(|_| raw_call(&app, M::POST, NEW, alice.clone(), input.clone())),
    )
    .await;
    let mut ids = std::collections::HashSet::new();
    for (status, headers, result) in posts {
        assert_eq!(status, StatusCode::CREATED);
        let id = headers["x-agent-disclosure-id"].to_str().unwrap();
        assert_eq!(id, headers["x-request-id"]);
        assert!(ids.insert(id.to_owned()));
        assert!(result["thread"].get("agentDisclosure").is_none());
        let path = format!("/api/v1/account/agent-disclosures/{id}");
        let saved = expect(&app, M::GET, &path, &alice, Value::Null, 200).await;
        assert_eq!(saved["objectId"], result["thread"]["id"]);
        assert_eq!(saved["agents"], input["agentDisclosure"]["agents"]);
        assert_eq!(saved["outcome"], "accepted");
        assert_eq!(saved["httpStatus"], 201);
        expect(&app, M::GET, &path, &bob, Value::Null, 404).await;
    }
    let elapsed = started.elapsed();
    eprintln!(
        "8 original creates + 8 owner reads + 8 foreign reads: {} ms",
        elapsed.as_millis()
    );
    assert!(elapsed < Duration::from_secs(10));
    input["visibility"] = json!("bad");
    let (status, headers, _) = raw_call(&app, M::POST, NEW, alice.clone(), input).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let path = format!(
        "/api/v1/account/agent-disclosures/{}",
        headers["x-agent-disclosure-id"].to_str().unwrap()
    );
    let failed = expect(&app, M::GET, &path, &alice, Value::Null, 200).await;
    assert_eq!(failed["outcome"], "failed");
    assert!(failed.get("objectId").is_none());
    // Real historical declarations used these five fields and may have unknown models.
    let id = OLD.rsplit('/').next().unwrap();
    let key = crate::auth::sha256(&json!(["https://issuer.test", "alice"]).to_string());
    db.collection::<mongodb::bson::Document>("agentDisclosures")
        .insert_one(doc! {
            "_id":{"owner":key,"receipt":id},"id":id,"revision":1i64,"area":"paper-review",
            "reference":"legacy","agents":[{"tool":"test","model":"unknown","role":"read"}]
        })
        .await
        .unwrap();
    assert_eq!(
        expect(&app, M::GET, OLD, &alice, Value::Null, 200).await["agents"][0]["model"],
        "unknown"
    );
}
