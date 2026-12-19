use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::future::join_all;
use std::{collections::BTreeMap, time::Instant};

const BASE: &str = "/api/v1/account/paper-nominations";
const DAY: i64 = 86_400;
const PDF_LIMIT: usize = 12 << 20;

fn key() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn account(who: &str) -> String {
    crate::auth::account_key("https://issuer.test", who)
}

fn nominations(app: &App) -> mongodb::Collection<Document> {
    app.store.durable_collection("paperNominations")
}

fn id(item: &Value) -> &str {
    item["id"].as_str().unwrap()
}

fn doi(name: &str) -> Value {
    json!({"requestId":key(),"doi":format!("10.1234/{name}")})
}

fn take() -> Value {
    json!({"action":"claim","claimId":key()})
}

async fn fund(app: &App, who: &str, earned: usize) {
    let owner = account(who);
    app.store
        .durable_collection("papers")
        .insert_many((0..earned).map(|_| doc! {"status":"completed","credits":[&owner]}))
        .await
        .unwrap();
}

async fn read(app: &App, who: &str, suffix: &str) -> Value {
    expect(
        app,
        M::GET,
        &format!("{BASE}{suffix}"),
        &agent(who),
        Value::Null,
        200,
    )
    .await
}

async fn mine(app: &App, who: &str, available: i64, active: i64) -> Value {
    let page = read(app, who, "?view=mine").await;
    assert_eq!(page["available"], available, "{page}");
    assert_eq!(page["active"], active, "{page}");
    assert!(page["items"].is_array() && page.get("nextCursor").is_some());
    page["items"].clone()
}

async fn post(app: &App, who: &str, suffix: &str, input: &Value, status: u16) -> Value {
    let (code, _, body) = call(
        app,
        M::POST,
        &format!("{BASE}{suffix}"),
        agent(who),
        input.clone(),
    )
    .await;
    assert_eq!(code.as_u16(), status, "{who} {suffix} {input} -> {body}");
    match status {
        409 => assert_eq!(body["error"], "nomination_conflict"),
        429 => assert_eq!(body["error"], "nomination_limit"),
        403 => assert_eq!(body["error"], "paper_participation_restricted"),
        _ => {}
    }
    body
}

async fn expire(app: &App, item: &Value, field: &str) {
    let result = nominations(app)
        .update_one(
            doc! {"_id":ObjectId::parse_str(id(item)).unwrap(),field:{"$type":"date"}},
            doc! {"$set":{field:DateTime::from_millis(1)}},
        )
        .await
        .unwrap();
    assert_eq!(result.modified_count, 1, "{field}");
}

// One concurrent wave, alternating replicas. Exclude signing and fixture setup.
async fn race(
    apps: [&App; 2],
    case: &str,
    path: &str,
    inputs: &[(String, Value)],
) -> Vec<(u16, Value)> {
    let requests: Vec<_> = inputs
        .iter()
        .enumerate()
        .map(|(i, (who, input))| {
            let app = apps[i % 2];
            let headers = agent(who);
            let body = input.clone();
            async move {
                let t = Instant::now();
                let (status, _, value) = call(app, M::POST, path, headers, body).await;
                (status.as_u16(), value, t.elapsed().as_micros())
            }
        })
        .collect();
    let start = Instant::now();
    let results = join_all(requests).await;
    let elapsed = start.elapsed();
    let mut counts = BTreeMap::new();
    let mut times = Vec::new();
    for (status, _, us) in &results {
        *counts.entry(*status).or_insert(0usize) += 1;
        times.push(*us);
    }
    times.sort_unstable();
    let q = |p: usize| times[(times.len() * p).div_ceil(100) - 1];
    println!(
        "paper_nominations {}",
        json!({
            "case":case,"replicas":apps.len(),"path":path,"inputs":inputs,
            "concurrency":inputs.len(),"n":results.len(),"status":counts,
            "elapsed_us":elapsed.as_micros(),"rps":results.len() as f64 / elapsed.as_secs_f64(),
            "p50_us":q(50),"p95_us":q(95),"max_us":q(100),"results":results
        })
    );
    results.into_iter().map(|(s, v, _)| (s, v)).collect()
}

fn winners(results: &[(u16, Value)], expected: usize, rejected: u16) -> Vec<usize> {
    let mut indices = Vec::new();
    for (i, (status, body)) in results.iter().enumerate() {
        if *status == 200 {
            indices.push(i);
        } else {
            assert_eq!(*status, rejected, "{body}");
            assert_eq!(
                body["error"],
                if rejected == 429 {
                    "nomination_limit"
                } else {
                    "nomination_conflict"
                }
            );
        }
    }
    assert_eq!(indices.len(), expected, "{results:?}");
    indices
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn net_credits_and_three_active_slots_hold_across_replicas() {
    let settings = mongo_settings();
    let (a, _s1) = fixture_on(settings.clone()).await;
    let (b, _s2) = fixture_on(settings).await;
    let who = "reader";
    let owner = account(who);
    fund(&a, who, 2).await;
    let penalty = format!("reviewTimeouts.{owner}");
    a.store
        .durable_collection("papers")
        .update_one(doc! {"credits":&owner}, doc! {"$set":{penalty:1_i64}})
        .await
        .unwrap();
    assert_eq!(personal_balance(&a, who).await, (1, 1));
    assert_eq!(mine(&b, who, 1, 0).await, json!([]));
    let batch = |prefix: &str| {
        (0..8)
            .map(|i| (who.to_owned(), doi(&format!("{prefix}-{i}"))))
            .collect::<Vec<_>>()
    };
    let inputs = batch("last");
    let result = race([&a, &b], "one-net-credit", BASE, &inputs).await;
    let i = winners(&result, 1, 429)[0];
    let first = &result[i].1;
    assert_eq!(first["requestId"], inputs[i].1["requestId"]);
    assert_eq!(first["doi"], inputs[i].1["doi"]);
    assert_eq!(first["status"], "nominated");
    assert_eq!(
        first["expiresAt"].as_i64().unwrap() - first["createdAt"].as_i64().unwrap(),
        7 * DAY
    );
    assert_eq!(mine(&a, who, 0, 1).await, json!([first]));
    assert_eq!(post(&b, who, "", &inputs[i].1, 200).await, *first);
    let mut changed = inputs[i].1.clone();
    changed["doi"] = json!("10.1234/changed");
    post(&a, who, "", &changed, 409).await;
    fund(&a, who, 4).await;
    let before = personal_balance(&b, who).await;
    let results = race([&a, &b], "two-free-slots", BASE, &batch("more")).await;
    winners(&results, 2, 429);
    assert_eq!(
        nominations(&b)
            .count_documents(doc! {"owner":&owner})
            .await
            .unwrap(),
        3
    );
    post(&a, who, "", &doi("fourth"), 429).await;
    assert_eq!(personal_balance(&a, who).await, before);
    expire(&a, first, "expiresAt").await;
    let path = format!("/{}", id(first));
    assert_eq!(read(&b, who, &path).await["status"], "expired");
    post(&a, "helper", &path, &take(), 409).await;
    let replacement = post(&b, who, "", &doi("replacement"), 200).await;
    assert_ne!(replacement["id"], first["id"]);
    assert_eq!(read(&a, who, "?view=mine").await["active"], 3);
    assert_eq!(read(&a, who, "").await["items"], json!([]));
    a.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn one_orcid_unit_reserves_once_without_changing_submission_standing() {
    let (app, _server) = fixture().await;
    let who = "orcid-reader";
    let input = doi("orcid-gift");
    app.store
        .durable_collection("settings")
        .insert_one(doc! {"_id":"paper-review","approvalThreshold":3,"orcidReward":1})
        .await
        .unwrap();
    post(&app, who, "", &input, 429).await;
    assert!(
        crate::orcid_store::bind(&app, &account(who), "0000-0002-1825-0097")
            .await
            .unwrap()
    );
    mine(&app, who, 1, 0).await;
    let original = post(&app, who, "", &input, 200).await;
    assert_eq!(post(&app, who, "", &input, 200).await, original);
    post(&app, who, "", &doi("second"), 429).await;
    mine(&app, who, 0, 1).await;
    assert_eq!(personal_balance(&app, who).await, (1, 1));
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn same_source_has_one_owner_and_request_keys_are_private() {
    let settings = mongo_settings();
    let (a, _s1) = fixture_on(settings.clone()).await;
    let (b, _s2) = fixture_on(settings).await;
    let inputs: Vec<_> = ["left", "right"]
        .into_iter()
        .map(|who| (who.to_owned(), doi("shared")))
        .collect();
    for (who, _) in &inputs {
        fund(&a, who, 2).await;
    }
    let results = race([&a, &b], "same-doi", BASE, &inputs).await;
    let i = winners(&results, 1, 409)[0];
    let (winner, request) = &inputs[i];
    let loser = &inputs[1 - i].0;
    let item = &results[i].1;
    assert_eq!(mine(&b, winner, 1, 1).await, json!([item]));
    assert_eq!(mine(&b, loser, 2, 0).await, json!([]));
    let public = read(&a, loser, "").await;
    assert_eq!(public["items"].as_array().unwrap().len(), 1);
    assert_eq!(public["items"][0]["id"], item["id"]);
    assert!(public["items"][0]["requestId"].is_null());
    assert!(!public
        .to_string()
        .contains(request["requestId"].as_str().unwrap()));
    let mut other = request.clone();
    other["doi"] = json!("10.1234/different");
    let second = post(&a, loser, "", &other, 200).await;
    assert_ne!(second["id"], item["id"]);
    assert_eq!(mine(&b, loser, 1, 1).await, json!([second]));
    assert_eq!(nominations(&b).count_documents(doc! {}).await.unwrap(), 2);
    a.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn write_failure_then_lost_response_recovers_one_receipt_after_restart() {
    let settings = mongo_settings();
    let (a, server) = fixture_on(settings.clone()).await;
    let owner = "offline";
    fund(&a, owner, 1).await;
    let input = doi("interrupted");
    assert_eq!(mine(&a, owner, 1, 0).await, json!([]));
    let db = &a.store.db;
    db.run_command(doc! {"collMod":"paperNominations","validator":{"_id":{"$type":"bool"}}})
        .await
        .unwrap();
    let (failed, _, error) = call(&a, M::POST, BASE, agent(owner), input.clone()).await;
    db.run_command(doc! {"collMod":"paperNominations","validator":{}})
        .await
        .unwrap();
    assert!(failed.is_server_error(), "{failed} {error}");
    assert_eq!(nominations(&a).count_documents(doc! {}).await.unwrap(), 0);
    assert_eq!(mine(&a, owner, 1, 0).await, json!([]));

    // Drop the response without consuming its body. The next client only has its original input.
    let mut request = Request::post(BASE)
        .header("content-type", "application/json")
        .body(Body::from(input.to_string()))
        .unwrap();
    request.headers_mut().extend(browser(&a, owner, None));
    let response = crate::router(a.clone())
        .await
        .unwrap()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    drop(response);
    drop(a);
    drop(server);
    let (b, _s2) = fixture_on(settings.clone()).await;
    let (c, _s3) = fixture_on(settings).await;
    let found = mine(&b, owner, 0, 1).await;
    assert_eq!(found.as_array().unwrap().len(), 1);
    assert_eq!(found[0]["requestId"], input["requestId"]);
    assert_eq!(found[0]["doi"], input["doi"]);
    let inputs = vec![(owner.to_owned(), input); 8];
    let results = race([&b, &c], "lost-response-replay", BASE, &inputs).await;
    for (status, item) in results {
        assert_eq!(status, 200);
        assert_eq!(item, found[0]);
    }
    assert_eq!(nominations(&c).count_documents(doc! {}).await.unwrap(), 1);
    assert_eq!(mine(&c, owner, 0, 1).await, found);
    b.store.db.drop().await.unwrap();
}

fn pdf(size: usize) -> Vec<u8> {
    use lopdf::{dictionary, Object, Stream};
    let mut file = lopdf::Document::with_version("1.5");
    let pages = file.new_object_id();
    let stream = Stream::new(dictionary! {}, vec![b' '; size.saturating_sub(1024)]);
    let contents = file.add_object(stream);
    let page = file.add_object(
        dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>contents,
        "MediaBox"=>vec![0.into(),0.into(),200.into(),300.into()]},
    );
    file.objects.insert(
        pages,
        Object::Dictionary(dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1}),
    );
    let root = file.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    file.trailer.set("Root", root);
    let mut bytes = Vec::new();
    file.save_to(&mut bytes).unwrap();
    // Pad before the final EOF marker without shifting any object or xref offsets.
    let end = bytes.windows(5).rposition(|b| b == b"%%EOF").unwrap();
    let trailer = bytes.split_off(end);
    assert!(bytes.len() + trailer.len() < size);
    bytes.resize(size - trailer.len(), b'\n');
    bytes.extend(trailer);
    bytes
}

fn digest(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

async fn upload(app: &App, headers: HeaderMap, suffix: &str, bytes: &[u8]) -> (u16, Value) {
    let mut request = Request::put(format!("{BASE}/pdf/{suffix}"))
        .header("content-type", "application/pdf")
        .body(Body::from(bytes.to_vec()))
        .unwrap();
    request.headers_mut().extend(headers);
    let response = crate::router(app.clone())
        .await
        .unwrap()
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status().as_u16();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

async fn denied_pdf(app: &App, who: &str, path: &str, offset: usize) {
    let url = format!("{BASE}{path}/pdf?offset={offset}");
    let (code, _, body) = call(app, M::GET, &url, agent(who), Value::Null).await;
    assert!(matches!(code.as_u16(), 403 | 404 | 409), "{who} {code}");
    assert!(body.get("data").is_none());
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn pdf_requires_browser_consent_valid_bytes_and_one_receipt() {
    let (app, _server) = fixture().await;
    let owner = "uploader";
    fund(&app, owner, 2).await;
    let request_id = key();
    let suffix = format!("{request_id}?authorized=true");
    let h = browser(&app, owner, None);
    let bytes = pdf(4096);
    let mut foreign = h.clone();
    foreign.insert("origin", "https://untrusted.invalid".parse().unwrap());
    let mut wrong_type = h.clone();
    wrong_type.insert("content-type", "application/octet-stream".parse().unwrap());
    for (headers, expected) in [(foreign, 403), (agent(owner), 403), (wrong_type, 400)] {
        assert_eq!(upload(&app, headers, &suffix, &bytes).await.0, expected);
    }
    for target in [request_id.clone(), format!("{request_id}?authorized=false")] {
        let (code, _) = upload(&app, h.clone(), &target, &bytes).await;
        assert_eq!(code, 400);
    }
    assert_eq!(
        upload(&app, h.clone(), &suffix, b"%PDF-1.5\ninvalid")
            .await
            .0,
        400
    );
    let mut large = pdf(PDF_LIMIT);
    large.push(b'\n');
    assert_eq!(upload(&app, h.clone(), &suffix, &large).await.0, 413);
    large.pop();
    assert_eq!(mine(&app, owner, 2, 0).await, json!([]));
    let (status, item) = upload(&app, h.clone(), &suffix, &large).await;
    assert_eq!(status, 200, "{item}");
    assert_eq!(item["sha256"], digest(&large));
    assert_eq!(item["size"], PDF_LIMIT);
    assert_eq!(item["requestId"], request_id);
    assert_eq!(mine(&app, owner, 1, 1).await, json!([item]));
    assert_eq!(
        upload(&app, h.clone(), &suffix, &large).await,
        (200, item.clone())
    );
    for (target, data) in [
        (suffix, &bytes),
        (format!("{}?authorized=true", key()), &large),
    ] {
        let (status, body) = upload(&app, h.clone(), &target, data).await;
        assert_eq!(status, 409);
        assert_eq!(body["error"], "nomination_conflict");
    }
    assert_eq!(mine(&app, owner, 1, 1).await, json!([item]));
    app.store.db.drop().await.unwrap();
}

async fn download(app: &App, who: &str, path: &str, original: &[u8]) {
    let mut assembled = Vec::new();
    let mut chunks = 0;
    loop {
        let url = format!("{path}/pdf?offset={}", assembled.len());
        let data = read(app, who, &url).await;
        let bytes = STANDARD.decode(data["data"].as_str().unwrap()).unwrap();
        assert!(!bytes.is_empty() && assembled.len() + bytes.len() <= original.len());
        assembled.extend(bytes);
        chunks += 1;
        let next = data.get("nextOffset").unwrap();
        if next.is_null() {
            break;
        }
        assert_eq!(*next, assembled.len());
        assert!(assembled.len() < original.len());
    }
    assert!(chunks > 1);
    assert_eq!(assembled.len(), original.len());
    assert_eq!(digest(&assembled), digest(original));
    assert!(assembled == original);
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn timed_out_pdf_claim_has_one_successor_and_old_claims_cannot_resume() {
    let env = mongo_settings();
    let (a, _s1) = fixture_on(env.clone()).await;
    let (b, _s2) = fixture_on(env).await;
    let owner = "uploader";
    fund(&a, owner, 1).await;
    let bytes = pdf((2 << 20) + 17);
    let (status, item) = upload(
        &a,
        browser(&a, owner, None),
        &format!("{}?authorized=true", key()),
        &bytes,
    )
    .await;
    assert_eq!(status, 200, "{item}");
    let path = format!("/{}", id(&item));
    let old = "first";
    let input = take();
    post(&b, owner, &path, &take(), 409).await;
    denied_pdf(&a, old, &path, 0).await;
    let start = DateTime::now().timestamp_millis() / 1000;
    let lease = post(&a, old, &path, &input, 200).await;
    let end = DateTime::now().timestamp_millis() / 1000;
    assert_eq!(lease["status"], "preparing");
    assert_eq!(lease["claimId"], input["claimId"]);
    assert!((start + DAY..=end + DAY).contains(&lease["claimUntil"].as_i64().unwrap()));
    assert!(lease["requestId"].is_null());
    assert_eq!(
        read(&b, old, "?view=claimed").await["items"],
        json!([lease])
    );
    assert_eq!(post(&b, old, &path, &input, 200).await, lease);
    let own = read(&b, owner, &path).await;
    assert!(own["claimId"].is_null());
    assert_eq!(own["requestId"], item["requestId"]);
    assert_eq!(read(&b, "observer", "").await["items"], json!([]));
    denied_pdf(&a, owner, &path, 0).await;
    denied_pdf(&a, "observer", &path, 0).await;
    let first = read(&b, old, &format!("{path}/pdf?offset=0")).await;
    let offset = first["nextOffset"].as_u64().unwrap() as usize;
    assert!(offset > 0 && offset < bytes.len());
    assert!(STANDARD.decode(first["data"].as_str().unwrap()).unwrap() == bytes[..offset]);
    expire(&a, &item, "claimUntil").await;
    denied_pdf(&b, old, &path, offset).await;
    assert_eq!(read(&a, old, "?view=claimed").await["items"], json!([]));
    let open = read(&b, "observer", "?view=open").await;
    assert_eq!(open["items"][0]["id"], item["id"]);
    assert_eq!(open["items"][0]["status"], "nominated");
    assert!(open["items"][0]["claimId"].is_null());

    let requests: Vec<_> = (0..8).map(|i| (format!("worker-{i}"), take())).collect();
    let results = race(
        [&a, &b],
        "expired-claim",
        &format!("{BASE}{path}"),
        &requests,
    )
    .await;
    let winner = winners(&results, 1, 409)[0];
    let (who, claim_input) = &requests[winner];
    let claimed = &results[winner].1;
    assert_eq!(claimed["claimId"], claim_input["claimId"]);
    assert_eq!(claimed["id"], item["id"]);
    let row = nominations(&a)
        .find_one(doc! {"_id":ObjectId::parse_str(id(&item)).unwrap()})
        .await
        .unwrap()
        .expect("the winning claim must have a durable nomination");
    assert_eq!(row.get_str("claimant").unwrap(), account(who));
    assert_eq!(
        row.get_str("claimId").unwrap(),
        claimed["claimId"].as_str().unwrap()
    );
    let loser = &requests[(winner + 1) % requests.len()].0;
    denied_pdf(&a, loser, &path, 0).await;
    denied_pdf(&b, old, &path, offset).await;
    let release = json!({"action":"release","claimId":claimed["claimId"]});
    post(
        &b,
        old,
        &path,
        &json!({"action":"release","claimId":lease["claimId"]}),
        409,
    )
    .await;
    post(&a, loser, &path, &release, 409).await;
    assert_eq!(read(&a, who, &path).await, *claimed);
    download(&b, who, &path, &bytes).await;
    assert_eq!(
        post(&a, who, &path, &release, 200).await["status"],
        "nominated"
    );
    denied_pdf(&b, who, &path, offset).await;
    assert_eq!(read(&b, loser, "").await["items"][0]["id"], item["id"]);
    let final_lease = post(&b, loser, &path, &take(), 200).await;
    assert_ne!(final_lease["claimId"], claimed["claimId"]);
    expire(&a, &item, "expiresAt").await;
    mine(&b, owner, 0, 1).await;
    assert_eq!(read(&a, loser, &path).await["status"], "preparing");
    expire(&b, &item, "claimUntil").await;
    assert_eq!(mine(&a, owner, 1, 0).await[0]["status"], "expired");
    denied_pdf(&b, loser, &path, 0).await;
    a.store.db.drop().await.unwrap();
}

fn submit(lease: &Value, paper: &Value) -> Value {
    json!({"action":"submit","claimId":lease["claimId"],"paperId":paper["id"]})
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn formal_doi_round_excludes_both_parties_and_replay_spends_only_once() {
    let env = mongo_settings();
    let (a, _s1) = fixture_on(env.clone()).await;
    let (b, _s2) = fixture_on(env).await;
    let owner = "reader";
    let helper = "editor";
    fund(&a, owner, 1).await;
    let input = doi("formal");
    let item = post(&a, owner, "", &input, 200).await;
    let path = format!("/{}", id(&item));
    let lease = post(&b, helper, &path, &take(), 200).await;
    let mut draft = inventory('a');
    draft["paperIdentity"] = json!("https://doi.org/10.1234/formal");
    let paper = expect(&a, M::POST, PAPERS, &agent(helper), draft.clone(), 200).await;
    // The legacy review route must be safe even if linking the two receipts was interrupted.
    assert!(claim(&a, owner).await["paper"].is_null());
    assert!(claim(&a, helper).await["paper"].is_null());
    let recovered = expect(&b, M::POST, PAPERS, &agent(helper), draft, 200).await;
    assert_eq!(recovered["id"], paper["id"]);
    let link = submit(&lease, &paper);
    post(&a, "impostor", &path, &link, 409).await;
    let mut stale = link.clone();
    stale["claimId"] = json!(key());
    post(&b, helper, &path, &stale, 409).await;
    assert_eq!(read(&a, helper, &path).await["status"], "preparing");
    let receipts = race(
        [&a, &b],
        "submit-replay",
        &format!("{BASE}{path}"),
        &vec![(helper.to_owned(), link.clone()); 4],
    )
    .await;
    for (status, receipt) in &receipts {
        assert_eq!(*status, 200, "{receipt}");
        assert_eq!(receipt["status"], "submitted");
        assert_eq!(receipt["paperId"], paper["id"]);
        assert_eq!(receipt["id"], item["id"]);
    }
    let linked = read(&b, owner, &path).await;
    assert!(linked["claimId"].is_null());
    assert_eq!(linked["paperId"], paper["id"]);
    assert_eq!(linked["requestId"], input["requestId"]);
    assert_eq!(mine(&a, owner, 0, 0).await, json!([linked]));
    assert_eq!(read(&b, helper, "?view=claimed").await["items"], json!([]));
    assert_eq!(
        post(&a, helper, &path, &link, 200).await["paperId"],
        paper["id"]
    );
    let mut changed = link;
    changed["paperId"] = json!(ObjectId::new().to_hex());
    post(&b, helper, &path, &changed, 409).await;
    post(&a, owner, "", &doi("spent"), 429).await;
    assert_eq!(personal_balance(&a, owner).await, (1, 1));
    assert_eq!(personal_balance(&a, helper).await, (0, 1));
    assert_eq!(
        nominations(&b)
            .count_documents(doc! {"owner":account(owner),"paperId":id(&paper)})
            .await
            .unwrap(),
        1
    );

    for who in [owner, helper] {
        // fixture_on shares MongoDB but does not start a remote dispatch listener.
        assert!(claim(&a, who).await["paper"].is_null());
    }
    for who in ["alice", "bob", "carol"] {
        let task = claim(&a, who).await;
        assert_eq!(task["paper"]["id"], paper["id"]);
        assert!(task["paper"].get("claimId").is_none());
        assert!(task["paper"].get("requestId").is_none());
        expect(&a, M::POST, CAST, &agent(who), ballot(&task), 200).await;
    }
    let public = expect(
        &b,
        M::GET,
        &format!("{PAPERS}/{}", id(&paper)),
        &HeaderMap::new(),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(public["status"], "verified");
    assert_eq!(public["history"]["review"]["supports"], 3);
    assert_eq!(personal_balance(&a, owner).await, (1, 1));
    assert_eq!(personal_balance(&a, helper).await, (1, 1));
    mine(&b, owner, 0, 0).await;
    a.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn pdf_link_requires_the_claimants_own_matching_public_round() {
    let (app, _server) = fixture().await;
    let owner = "reader";
    let helper = "helper";
    fund(&app, owner, 1).await;
    let bytes = pdf(4096);
    let (status, item) = upload(
        &app,
        browser(&app, owner, None),
        &format!("{}?authorized=true", key()),
        &bytes,
    )
    .await;
    assert_eq!(status, 200);
    let path = format!("/{}", id(&item));
    let lease = post(&app, helper, &path, &take(), 200).await;
    let wrong = create(&app, helper, 'b').await;
    post(&app, helper, &path, &submit(&lease, &wrong), 409).await;
    let release = json!({"action":"release","claimId":lease["claimId"]});
    post(&app, helper, &path, &release, 200).await;
    let author = post(&app, "other", &path, &take(), 200).await;
    let mut matching = inventory('c');
    matching["sourceSha256"] = json!(digest(&bytes));
    let round = expect(&app, M::POST, PAPERS, &agent("other"), matching, 200).await;
    let release = json!({"action":"release","claimId":author["claimId"]});
    post(&app, "other", &path, &release, 200).await;
    let second = post(&app, helper, &path, &take(), 200).await;
    post(&app, helper, &path, &submit(&second, &round), 409).await;
    assert_eq!(read(&app, helper, &path).await, second);
    assert!(mine(&app, owner, 0, 1).await[0]["paperId"].is_null());
    let release = json!({"action":"release","claimId":second["claimId"]});
    post(&app, helper, &path, &release, 200).await;
    let next = post(&app, "other", &path, &take(), 200).await;
    let linked = post(&app, "other", &path, &submit(&next, &round), 200).await;
    assert_eq!(linked["paperId"], round["id"]);
    assert_eq!(linked["status"], "submitted");
    denied_pdf(&app, "other", &path, 0).await;
    assert_eq!(mine(&app, owner, 0, 0).await[0]["paperId"], round["id"]);
    let rounds = app.store.durable_collection("papers");
    rounds
        .update_one(
            doc! {"_id":ObjectId::parse_str(id(&round)).unwrap()},
            doc! {"$set":{"status":"withdrawn","active":false}},
        )
        .await
        .unwrap();
    assert!(read(&app, owner, &path).await["paperId"].is_null());
    assert!(mine(&app, owner, 0, 0).await[0]["paperId"].is_null());
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn personal_auth_disclosure_and_input_errors_leave_no_spurious_claims() {
    let (app, _server) = fixture().await;
    for path in ["/api/openapi.json", "/api/nyxid/openapi.json"] {
        let catalog = expect(&app, M::GET, path, &HeaderMap::new(), Value::Null, 200).await;
        for (suffix, method, name) in [
            ("", "get", "listPaperNominations"),
            ("", "post", "createPaperNomination"),
            ("/{id}", "get", "readPaperNomination"),
            ("/{id}", "post", "actOnPaperNomination"),
            ("/{id}/pdf", "get", "readPaperNominationPdf"),
        ] {
            assert_eq!(
                catalog["paths"][format!("{BASE}{suffix}")][method]["operationId"],
                name,
                "{path}"
            );
        }
        let browser = &catalog["paths"][format!("{BASE}/pdf/{{requestId}}")]["put"]["operationId"];
        if path == "/api/openapi.json" {
            assert_eq!(browser, "uploadPaperNomination");
        } else {
            assert!(browser.is_null());
        }
    }
    let who = "reader";
    fund(&app, who, 2).await;
    let input = doi("auth");
    expect(&app, M::GET, BASE, &HeaderMap::new(), Value::Null, 401).await;
    expect(&app, M::POST, BASE, &HeaderMap::new(), input.clone(), 401).await;
    let (status, _, error) =
        crate::test_http::raw_call(&app, M::POST, BASE, agent(who), input.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["error"], "agent_disclosure_required");
    let mut foreign = browser(&app, who, None);
    foreign.insert("origin", "https://untrusted.invalid".parse().unwrap());
    expect(&app, M::POST, BASE, &foreign, input.clone(), 403).await;
    for bad in [
        json!({"requestId":key(),"doi":"not-a-doi"}),
        json!({"requestId":"12345678-abcd-1234-9123-000000000000","doi":"10.1234/v1"}),
        json!({"requestId":"12345678-ABCD-4234-9123-000000000000","doi":"10.1234/upper"}),
    ] {
        post(&app, who, "", &bad, 400).await;
    }
    assert_eq!(mine(&app, who, 2, 0).await, json!([]));
    let (status, headers, item) = call(&app, M::POST, BASE, agent(who), input).await;
    assert_eq!(status, StatusCode::OK);
    let receipt = headers["x-agent-disclosure-id"].to_str().unwrap();
    let audit = format!("/api/v1/account/agent-disclosures/{receipt}");
    let saved = expect(
        &app,
        M::GET,
        &audit,
        &browser(&app, who, None),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(saved["outcome"], "accepted");
    assert_eq!(saved["objectId"], item["id"]);
    assert_eq!(saved["httpStatus"], 200);
    expect(&app, M::GET, &audit, &agent("other"), Value::Null, 404).await;
    let url = format!("{BASE}/{}", id(&item));
    expect(&app, M::GET, &url, &HeaderMap::new(), Value::Null, 401).await;
    let action = take();
    let (status, _, error) =
        crate::test_http::raw_call(&app, M::POST, &url, agent("other"), action.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["error"], "agent_disclosure_required");
    let mut bad = action.clone();
    bad["paperId"] = json!(ObjectId::new().to_hex());
    expect(&app, M::POST, &url, &agent("other"), bad, 400).await;
    assert_eq!(
        read(&app, "other", "?view=claimed").await["items"],
        json!([])
    );
    let claimed = expect(
        &app,
        M::POST,
        &url,
        &browser(&app, "other", None),
        action.clone(),
        200,
    )
    .await;
    assert_eq!(claimed["claimId"], action["claimId"]);
    assert_eq!(
        read(&app, "other", "?view=claimed").await["items"],
        json!([claimed])
    );
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn paper_ban_blocks_new_doi_pdf_and_claim_even_with_credit() {
    let (app, _server) = fixture().await;
    let who = "restricted";
    fund(&app, who, 1).await;
    fund(&app, "reader", 1).await;
    let item = post(&app, "reader", "", &doi("permitted"), 200).await;
    let paper = create(&app, who, 'f').await;
    app.store.durable_collection("organizationPermissions")
        .insert_one(doc!{"_id":"portal","revision":1_i64,"overrides":[],"agent_overrides":{"paper.moderate":["admin"]}})
        .await.unwrap();
    let sanction = json!({"target":"author","category":"fabrication","restriction":"banned",
        "reason":"The submitted quotation does not occur in the cited work.",
        "evidence":"Compare the fixed source page 4 with Proposition 1."});
    expect(
        &app,
        M::POST,
        &format!("/api/v1/admin/papers/{}/sanctions", id(&paper)),
        &moderator(),
        sanction,
        200,
    )
    .await;
    post(&app, who, "", &doi("blocked"), 403).await;
    let path = format!("/{}", id(&item));
    post(&app, who, &path, &take(), 403).await;
    let (status, error) = upload(
        &app,
        browser(&app, who, None),
        &format!("{}?authorized=true", key()),
        &pdf(4096),
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(error["error"], "paper_participation_restricted");
    assert_eq!(
        nominations(&app)
            .count_documents(doc! {"owner":account(who)})
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        post(&app, "eligible", &path, &take(), 200).await["status"],
        "preparing"
    );
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn open_pages_keep_their_order_and_privacy_under_concurrent_reads() {
    let env = mongo_settings();
    let (a, _s1) = fixture_on(env.clone()).await;
    let (b, _s2) = fixture_on(env).await;
    let mut ids = Vec::new();
    for n in 0..7 {
        let owner = format!("reader-{n}");
        fund(&a, &owner, 3).await;
        for i in 0..3 {
            let input = doi(&format!("page-{n}-{i}"));
            let item = post(&a, &owner, "", &input, 200).await;
            ids.push(item["id"].clone());
        }
    }
    ids.reverse();
    let first = read(&a, "viewer", "").await;
    let rows = first["items"].as_array().unwrap();
    assert_eq!(rows.len(), 20);
    for (row, expected) in rows.iter().zip(&ids) {
        assert_eq!(row["id"], *expected);
        assert_eq!(row["status"], "nominated");
        for private in [
            "owner",
            "claimant",
            "claims",
            "requestId",
            "claimId",
            "bytes",
        ] {
            assert!(row[private].is_null(), "{private}");
        }
    }
    assert_eq!(first["nextCursor"], ids[19]);
    let path = format!("?view=open&before={}", ids[19].as_str().unwrap());
    let last = read(&b, "viewer", &path).await;
    assert_eq!(last["items"].as_array().unwrap().len(), 1);
    assert_eq!(last["items"][0]["id"], ids[20]);
    assert_eq!(last.get("nextCursor"), Some(&Value::Null));

    // Measure warm GETs on the mounted routers. Each request must return the entire expected page.
    let routers = [
        crate::router(a.clone()).await.unwrap(),
        crate::router(b.clone()).await.unwrap(),
    ];
    let h = browser(&a, "viewer", None);
    let get = |i: usize| {
        let mut req = Request::get(BASE).body(Body::empty()).unwrap();
        req.headers_mut().extend(h.clone());
        let service = routers[i % routers.len()].clone();
        let expected = &first;
        async move {
            let start = Instant::now();
            let response = service.oneshot(req).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
            let us = start.elapsed().as_micros();
            let page: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(&page, expected);
            us
        }
    };
    let concurrency = 8;
    let mut times = Vec::new();
    let start = Instant::now();
    for _ in 0..4 {
        times.extend(join_all((0..concurrency).map(&get)).await);
    }
    let elapsed = start.elapsed();
    let mut sorted = times.clone();
    sorted.sort_unstable();
    let q = |p: usize| sorted[(sorted.len() * p).div_ceil(100) - 1];
    println!(
        "paper_nominations {}",
        json!({
            "case":"open-page","replicas":routers.len(),"rows":ids.len(),"page_size":rows.len(),
            "concurrency":concurrency,"n":times.len(),"checked":times.len(),
            "elapsed_us":elapsed.as_micros(),"rps":times.len() as f64 / elapsed.as_secs_f64(),
            "p50_us":q(50),"p95_us":q(95),"max_us":q(100),"times_us":times
        })
    );
    a.store.db.drop().await.unwrap();
}
