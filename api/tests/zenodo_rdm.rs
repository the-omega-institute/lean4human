use super::*;
pub(crate) fn work(seed: u8) -> Value {
    let team = "The Omega Institute";
    let affiliation = "A project of ChronoAI Pte. Ltd., Singapore";
    json!({"work":format!("lean4human-{}",sha(&[seed])),"current_version":1,"doi":null,
        "title":"Offline mock only","abstract_text":"Test <sample>","published_on":"2099-02-03T00:00:00Z",
        "license":"CC-BY-4.0","pdf":{"bytes":3,"sha256":sha(b"pdf")},"source":{"bytes":3,"sha256":sha(b"zip")},
        "authors":[{"name":"Alex Example"},{"name":team,"affiliation":affiliation}],
        "authorship":{"track":"joint","company_approval":"a".repeat(40),"authors_approved":true},
        "creators":[{"person_or_org":{"type":"personal","family_name":"Example","given_name":"Alex"}},
        {"person_or_org":{"type":"organizational","name":team},"affiliations":[{"name":affiliation}]}]})
}
#[test]
fn operation_key_matches_canonical_edition() {
    assert_eq!(
        operation_key(&work(1)).unwrap(),
        "archive-e8efdd3509d9a68c046aefa5f5a6b16c56f4450ba653e6c75f1da3b4c1c94935"
    );
}

#[derive(Default)]
struct Memory(Option<Value>);
impl Checkpoints for Memory {
    fn get(&mut self, _: &str) -> Result<Option<Value>> {
        Ok(self.0.clone())
    }
    fn create(&mut self, j: &Value) -> Result<()> {
        if self.0.is_some() {
            return Err(Error::Conflict("already exists"));
        }
        self.save(j)
    }
    fn save(&mut self, j: &Value) -> Result<()> {
        self.0 = Some(j.clone());
        Ok(())
    }
}
#[derive(Default)]
struct Mock {
    draft: Value,
    writes: usize,
    timeout: usize,
    reject: usize,
    rejection_status: Option<u16>,
    readable_on_put: bool,
    corrupt: bool,
    changed: bool,
    hide: bool,
    foreign: bool,
    create_owner: Option<Value>,
    final_owner: Option<Value>,
}
fn list(status: &str) -> Value {
    json!({"enabled":true,"entries":[{"key":"paper.pdf","size":3,"status":status},{"key":"source.zip","size":3,"status":status}]})
}
impl Transport for Mock {
    fn request(&mut self, m: &str, p: &str, b: &[u8], limit: usize) -> Result<Vec<u8>> {
        if m != "GET" {
            self.writes += 1;
            if self.reject == self.writes {
                self.reject = 0;
                return Err(Error::Rejected(self.rejection_status.unwrap_or(422)));
            }
        }
        let v = match (m, p) {
            ("POST", "/41/versions") => {
                assert!(b.is_empty());
                self.draft = json!({"id":"42","parent":{"id":"40","access":{"owned_by":{"user":77}}},"versions":{"index":2},"is_published":false});
                self.draft.clone()
            }
            ("PUT", "/42/draft") => {
                let updated: Value = serde_json::from_slice(b).unwrap();
                assert_eq!(
                    updated["metadata"]["version"],
                    self.draft["versions"]["index"].to_string()
                );
                assert_eq!(updated["metadata"]["publisher"], "Zenodo");
                self.draft
                    .as_object_mut()
                    .unwrap()
                    .extend(updated.as_object().unwrap().clone());
                self.draft.clone()
            }
            ("POST", "") => {
                self.draft = serde_json::from_slice(b).unwrap();
                let meta = &self.draft["metadata"];
                assert_eq!(
                    meta["creators"][1]["person_or_org"]["type"],
                    "organizational"
                );
                assert_eq!(meta["rights"][0]["id"], "cc-by-4.0");
                assert_eq!(meta["subjects"].as_array().unwrap().len(), 2);
                assert_eq!(meta["resource_type"]["id"], "publication-preprint");
                assert!(self.draft.get("pids").is_none());
                self.draft["id"] = json!("42");
                self.draft["parent"] = json!({"access":{"owned_by":{"user":self.create_owner.clone().unwrap_or(json!(77))}}});
                self.draft["is_published"] = json!(false);
                self.draft["versions"] = json!({"index":1});
                self.draft.clone()
            }
            ("GET", "/42/draft") => {
                let mut d = self.draft.clone();
                if self.changed {
                    d["metadata"]["creators"][1]["person_or_org"]["type"] = json!("personal");
                }
                if let Some(owner) = &self.final_owner {
                    d["parent"]["access"]["owned_by"]["user"] = owner.clone();
                }
                d
            }
            ("POST", "/42/draft/files") => {
                assert_eq!(
                    serde_json::from_slice::<Value>(b).unwrap(),
                    json!([{"key":"paper.pdf"},{"key":"source.zip"}])
                );
                list("pending")
            }
            ("PUT", "/42/draft/files/paper.pdf/content") => {
                assert_eq!(b, b"pdf");
                if self.readable_on_put {
                    return Ok(list("completed")["entries"][0].to_string().into_bytes());
                }
                json!({"key":"paper.pdf","status":"pending"})
            }
            ("PUT", "/42/draft/files/source.zip/content") => {
                assert_eq!(b, b"zip");
                if self.readable_on_put {
                    return Ok(list("completed")["entries"][1].to_string().into_bytes());
                }
                json!({"key":"source.zip","status":"pending"})
            }
            ("POST", "/42/draft/files/paper.pdf/commit") => list("completed")["entries"][0].clone(),
            ("POST", "/42/draft/files/source.zip/commit") => {
                list("completed")["entries"][1].clone()
            }
            ("GET", "/42/draft/files") => list("completed"),
            ("GET", "/42/draft/files/paper.pdf/content") => {
                assert_eq!(limit, 3);
                return Ok(if self.corrupt { b"bad" } else { b"pdf" }.to_vec());
            }
            ("GET", "/42/draft/files/source.zip/content") => {
                assert_eq!(limit, 3);
                return Ok(if self.corrupt { b"bad" } else { b"zip" }.to_vec());
            }
            ("POST", "/42/draft/actions/publish") => {
                assert!(b.is_empty());
                self.draft["is_published"] = json!(true);
                self.draft["is_draft"] = json!(false);
                self.draft["status"] = json!("published");
                self.draft["pids"] = json!({"doi":{"identifier":"10.5281/zenodo.42"}});
                self.draft.clone()
            }
            ("GET", "/42") => {
                if self.hide {
                    return Err(Error::Read("RDM metadata", 404));
                }
                let mut d = self.draft.clone();
                if self.foreign {
                    d["pids"]["doi"]["identifier"] = json!("10.5281/zenodo.41")
                }
                d
            }
            _ => panic!("unexpected request {m} {p}"),
        };
        if m != "GET" && self.timeout == self.writes {
            return Err(Error::Uncertain("simulated transport interruption"));
        }
        Ok(v.to_string().into_bytes())
    }
}
fn attempt(w: &Value, l: &mut Memory, h: &mut Mock) -> Result<String> {
    run("77", w, b"pdf", b"zip", l, &|_| Ok(()), h)
}

#[test]
fn readable_put_uses_normal_file_commit_and_exactly_one_publish() {
    let mut h = Mock {
        readable_on_put: true,
        ..Default::default()
    };
    let mut ledger = Memory::default();
    assert_eq!(
        attempt(&work(1), &mut ledger, &mut h).unwrap(),
        "10.5281/zenodo.42"
    );
    assert_eq!(h.writes, 7);
}

#[test]
fn acknowledged_put_recovers_only_the_original_readable_bytes() {
    for (step, write, index) in [("put_pdf", 3, 0), ("put_source", 5, 1)] {
        let w = work(1);
        let mut h = Mock {
            timeout: write,
            ..Default::default()
        };
        let mut ledger = Memory::default();
        assert!(attempt(&w, &mut ledger, &mut h).is_err());
        let mut original = ledger.0.unwrap();
        original["steps"][step]["response_sha256"] = json!(sha(list("completed")["entries"]
            [index]
            .to_string()
            .as_bytes()));
        for fail in ["request", "bytes", "owner", "receipt", ""] {
            let mut l = Memory(Some(original.clone()));
            let mut server = Mock {
                draft: h.draft.clone(),
                ..Default::default()
            };
            if fail == "request" {
                l.0.as_mut().unwrap()["steps"][step]["request_sha256"] = json!("0".repeat(64));
            }
            if fail == "receipt" {
                l.0.as_mut().unwrap()["steps"][step]["response_sha256"] = Value::Null;
            }
            if fail == "owner" {
                server.final_owner = Some(json!(78));
            }
            if fail == "bytes" {
                server.corrupt = true;
            }
            let result = attempt(&w, &mut l, &mut server);
            if fail.is_empty() {
                assert_eq!(result.unwrap(), "10.5281/zenodo.42");
                assert_eq!(server.writes, 7 - write);
                assert!(attempt(&w, &mut l, &mut server).is_ok());
                assert_eq!(server.writes, 7 - write);
            } else {
                assert!(result.is_err(), "{fail}");
                assert_eq!(server.writes, 0, "{fail}");
            }
        }
    }
}
#[test]
fn two_independent_editions_do_not_repeat_publication() {
    for seed in [1, 2] {
        let w = work(seed);
        let (mut l, mut h) = (Memory::default(), Mock::default());
        for _ in 0..2 {
            assert_eq!(attempt(&w, &mut l, &mut h).unwrap(), "10.5281/zenodo.42");
            assert_eq!(h.writes, 7);
        }
        let j = l.0.unwrap();
        assert_eq!(j["phase"], "published");
        assert_eq!(j["deposit_id"], 42);
        assert_eq!(
            h.draft["metadata"]["subjects"],
            json!([{"subject":w["work"]},{"subject":j["key"]}])
        );
        assert!(!j.to_string().contains("Alex"));
    }
}
#[test]
fn revoke_at_each_boundary_then_resume_without_duplicate_writes() {
    for stop in 1..=7 {
        let w = work(1);
        let (mut l, mut h) = (Memory::default(), Mock::default());
        let calls = std::cell::Cell::new(0);
        let check = |publishing| {
            calls.set(calls.get() + 1);
            assert_eq!(publishing, calls.get() == 7);
            ensure(calls.get() != stop, "withdrawn")
        };
        assert!(run("77", &w, b"pdf", b"zip", &mut l, &check, &mut h).is_err());
        assert_eq!(h.writes, stop - 1);
        attempt(&w, &mut l, &mut h).unwrap();
        assert_eq!(h.writes, 7);
    }
}
#[test]
fn uncertain_write_survives_restart_without_resend() {
    for timeout in 1..=7 {
        let w = work(1);
        let mut l = Memory::default();
        let mut h = Mock {
            timeout,
            hide: true,
            ..Default::default()
        };
        assert!(attempt(&w, &mut l, &mut h).is_err());
        assert_eq!(h.writes, timeout);
        h.hide = false;
        let result = attempt(&w, &mut l, &mut h);
        if timeout == 7 {
            assert_eq!(result.unwrap(), "10.5281/zenodo.42");
        } else {
            assert!(result.is_err());
        }
        assert_eq!(h.writes, timeout);
    }
}

#[test]
fn refuses_invalid_or_cited_work_before_any_write() {
    for (path, value) in [
        ("/doi", json!("10.5281/zenodo.42")),
        ("/current_version", json!(2)),
        ("/license", json!("unlicensed")),
        ("/authorship/track", json!("individual")),
        ("/authorship/authors_approved", json!(false)),
        ("/authorship/company_approval", Value::Null),
        ("/authors/1/name", json!("A different organization")),
        ("/creators/1/person_or_org/type", json!("personal")),
        ("/creators/0/person_or_org/family_name", json!("Other")),
        ("/creators/1/affiliations/0/name", json!("not approved")),
        ("/pdf/sha256", json!("0".repeat(64))),
        ("/source/bytes", json!(1)),
    ] {
        let mut w = work(1);
        *w.pointer_mut(path).unwrap() = value;
        let (mut l, mut h) = (Memory::default(), Mock::default());
        assert!(attempt(&w, &mut l, &mut h).is_err(), "{path}");
        assert_eq!(h.writes, 0);
        assert!(l.0.is_none());
    }
}
#[test]
fn blocks_another_record_or_draft_changed_before_publish() {
    for h in [
        Mock {
            changed: true,
            ..Default::default()
        },
        Mock {
            corrupt: true,
            ..Default::default()
        },
    ] {
        let mut h = h;
        let mut l = Memory::default();
        let w = work(1);
        for _ in 0..2 {
            assert!(attempt(&w, &mut l, &mut h).is_err());
            assert_eq!(h.writes, 6);
        }
    }
    let (mut l, mut h) = (
        Memory::default(),
        Mock {
            foreign: true,
            ..Default::default()
        },
    );
    for _ in 0..2 {
        assert!(matches!(
            attempt(&work(1), &mut l, &mut h),
            Err(Error::Uncertain(_))
        ));
        assert_eq!(h.writes, 7);
    }
    h.foreign = false;
    assert_eq!(
        attempt(&work(1), &mut l, &mut h).unwrap(),
        "10.5281/zenodo.42"
    );
    assert_eq!(h.writes, 7);
}
#[test]
fn definite_rejection_only_allows_the_exact_same_request() {
    for (reject, status) in (1..=7).flat_map(|step| [(step, 422), (step, 401)]) {
        let w = work(1);
        let mut h = Mock {
            reject,
            rejection_status: Some(status),
            ..Default::default()
        };
        let mut l = Memory::default();
        assert!(matches!(
            attempt(&w, &mut l, &mut h),
            Err(Error::Rejected(s)) if s == status
        ));
        let mut other = w.clone();
        other["authorship"]["company_approval"] = json!("b".repeat(40));
        assert!(matches!(
            attempt(&other, &mut l, &mut h),
            Err(Error::Conflict(_))
        ));
        assert_eq!(h.writes, reject);
        attempt(&w, &mut l, &mut h).unwrap();
        assert_eq!(h.writes, 8);
    }
}

struct Loss {
    store: Memory,
    fail: usize,
    saves: usize,
}
impl Checkpoints for Loss {
    fn get(&mut self, k: &str) -> Result<Option<Value>> {
        self.store.get(k)
    }
    fn create(&mut self, j: &Value) -> Result<()> {
        self.store.create(j)
    }
    fn save(&mut self, j: &Value) -> Result<()> {
        self.saves += 1;
        if self.saves == self.fail {
            return Err(Error::Dependency("simulated disk error"));
        }
        self.store.save(j)
    }
}
#[test]
fn crash_before_intent_or_after_send_does_not_resend() {
    for fail in 1..=15 {
        let mut l = Loss {
            store: Memory::default(),
            fail,
            saves: 0,
        };
        let mut h = Mock::default();
        let w = work(1);
        assert!(run("77", &w, b"pdf", b"zip", &mut l, &|_| Ok(()), &mut h).is_err());
        let first = h.writes;
        assert_eq!(first, (fail / 2).min(7));
        let next = attempt(&w, &mut l.store, &mut h);
        if fail % 2 == 0 && fail <= 12 {
            assert!(matches!(next, Err(Error::Uncertain(_))));
            assert_eq!(h.writes, first);
        } else {
            assert!(next.is_ok(), "{fail} {next:?}");
            assert_eq!(h.writes, 7);
        }
    }
}
#[test]
fn orcid_preserved_and_registry_response_must_be_well_formed() {
    let mut w = work(1);
    w["authors"][0]["orcid"] = json!("0000-0002-1825-0097");
    let mut l = Memory::default();
    let mut h = Mock::default();
    assert!(attempt(&w, &mut l, &mut h).is_err());
    assert_eq!(h.writes, 0);
    w["creators"][0]["person_or_org"]["identifiers"] =
        json!([{"scheme":"orcid","identifier":w["authors"][0]["orcid"]}]);
    let expected = metadata::draft(&w, &operation_key(&w).unwrap()).unwrap();
    attempt(&w, &mut l, &mut h).unwrap();
    let mut d = h.draft;
    d["metadata"]["creators"][0]["person_or_org"]["name"] = json!("Example, Alex");
    metadata::verify(&d, &expected, &w, 42, true).unwrap();
    d["metadata"]["creators"][0] = json!("invalid");
    assert!(metadata::verify(&d, &expected, &w, 42, true).is_err());
}

#[test]
fn shared_store_keeps_distinct_works_and_conflicting_draft_pid_is_blocked() {
    #[derive(Default)]
    struct Shared(std::collections::BTreeMap<String, Value>);
    impl Checkpoints for Shared {
        fn get(&mut self, k: &str) -> Result<Option<Value>> {
            Ok(self.0.get(k).cloned())
        }
        fn create(&mut self, j: &Value) -> Result<()> {
            ensure(!self.0.contains_key(text(&j["key"])), "duplicate key")?;
            self.save(j)
        }
        fn save(&mut self, j: &Value) -> Result<()> {
            self.0.insert(text(&j["key"]).to_owned(), j.clone());
            Ok(())
        }
    }
    let mut ledger = Shared::default();
    let mut one = Mock::default();
    let mut two = Mock {
        reject: 2,
        ..Default::default()
    };
    let mut call = |seed, h: &mut Mock| {
        run(
            "77",
            &work(seed),
            b"pdf",
            b"zip",
            &mut ledger,
            &|_| Ok(()),
            h,
        )
    };
    call(1, &mut one).unwrap();
    assert!(matches!(call(2, &mut two), Err(Error::Rejected(422))));
    two.draft["pids"] = json!({"doi":{"provider":"external","identifier":"10.5281/zenodo.99"}});
    assert!(call(2, &mut two).is_err());
    assert_eq!(two.writes, 2);
    two.draft["pids"] = json!({});
    call(2, &mut two).unwrap();
    call(1, &mut one).unwrap();
    assert_eq!(one.writes, 7);
    assert_eq!(ledger.0.len(), 2);
}

#[test]
fn ambiguous_create_acknowledgement_is_read_only_on_replay() {
    struct Malformed(usize);
    impl Transport for Malformed {
        fn request(&mut self, method: &str, path: &str, _: &[u8], _: usize) -> Result<Vec<u8>> {
            self.0 += 1;
            assert_eq!((method, path), ("POST", ""));
            Ok(b"not-json private response".to_vec())
        }
    }
    let mut http = Malformed(0);
    let mut ledger = Memory::default();
    for _ in 0..2 {
        let e = run(
            "77",
            &work(1),
            b"pdf",
            b"zip",
            &mut ledger,
            &|_| Ok(()),
            &mut http,
        )
        .unwrap_err();
        assert!(matches!(e, Error::Uncertain(_)));
        assert!(!format!("{e:?}").contains("private response"));
    }
    assert_eq!(http.0, 1);
    assert!(!ledger.0.unwrap().to_string().contains("private response"));
}
mod request_builder {
    use super::http::{Client, RDM};
    use reqwest::header;
    #[test]
    fn constructs_requests_offline_no_credentials_in_diagnostics_or_url() {
        let fake = "mock-only-1234";
        let c = Client::new(fake, "https://zenodo.org").unwrap();
        for (method, path, body, accept) in [
            ("POST", "", b"{}".as_slice(), RDM),
            (
                "PUT",
                "/42/draft/files/source.zip/content",
                b"zip",
                "application/json",
            ),
            ("GET", "/42/draft/files/paper.pdf/content", b"", "*/*"),
            ("GET", "/42", b"", RDM),
            ("POST", "/42/draft/actions/publish", b"", RDM),
        ] {
            let req = c.build(method, path, body).unwrap();
            assert_eq!(
                req.url().as_str(),
                format!("https://zenodo.org/api/records{path}")
            );
            assert_eq!(req.headers()[header::ACCEPT], accept);
            assert!(req.headers()[header::AUTHORIZATION].is_sensitive());
            assert!(!format!("{req:?}").contains(fake));
            if !body.is_empty() {
                assert_eq!(
                    req.headers()[header::CONTENT_TYPE],
                    if method == "PUT" {
                        "application/octet-stream"
                    } else {
                        "application/json"
                    }
                );
            }
        }
        for path in [
            "https://example.invalid",
            "/../",
            "/42?access_token=x",
            "/42#other",
        ] {
            assert!(c.build("GET", path, &[]).is_err());
        }
        for t in ["", "x\r\ny", "a b"] {
            assert!(Client::new(t, "https://zenodo.org").is_err())
        }
    }
}

#[test]
fn owner_checked_on_create_and_again_just_before_publish() {
    for user in [json!(78), json!("077"), json!(0), json!(77.0), Value::Null] {
        for create in [true, false] {
            let mut h = Mock {
                create_owner: create.then(|| user.clone()),
                final_owner: (!create).then(|| user.clone()),
                ..Mock::default()
            };
            let mut ledger = Memory::default();
            for _ in 0..2 {
                assert!(
                    attempt(&work(1), &mut ledger, &mut h).is_err(),
                    "mismatched draft owner accepted: {user}, create={create}"
                );
                assert_eq!(h.writes, if create { 1 } else { 6 });
            }
        }
    }
}

type Interceptor = Box<dyn FnMut(reqwest::blocking::Request, usize) -> Result<Vec<u8>>>;
thread_local! {
    static MOCK_HTTP: std::cell::RefCell<Option<Interceptor>> = const { std::cell::RefCell::new(None) };
}

/// Install on the blocking worker executing deposit. Separate replicas can
/// capture clones of one shared mock, with no global test or network fallback.
pub(crate) fn with_mock_http<T>(
    handle: impl FnMut(reqwest::blocking::Request, usize) -> Result<Vec<u8>> + 'static,
    run: impl FnOnce() -> T,
) -> T {
    struct Reset(Option<Interceptor>);
    impl Drop for Reset {
        fn drop(&mut self) {
            MOCK_HTTP.replace(self.0.take());
        }
    }
    let _reset = Reset(MOCK_HTTP.replace(Some(Box::new(handle))));
    run()
}
pub(super) fn intercept(req: reqwest::blocking::Request, limit: usize) -> Result<Vec<u8>> {
    let body = MOCK_HTTP.with_borrow_mut(|hook| {
        hook.as_mut().expect("test requires a local RDM HTTP mock")(req, limit)
    })?;
    ensure(body.len() <= limit, "oversized RDM response")?;
    Ok(body)
}

#[test]
fn blocking_deposit_recovers_only_original_record_for_same_platform() {
    let mut mock = Mock {
        timeout: 7,
        create_owner: Some(json!("77")),
        ..Default::default()
    };
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let observed = calls.clone();
    with_mock_http(
        move |req, limit| {
            let method = req.method().as_str();
            let path = req
                .url()
                .as_str()
                .strip_prefix("https://zenodo.org/api/records")
                .unwrap();
            let body = req.body().and_then(|v| v.as_bytes()).unwrap_or_default();
            let header = &req.headers()["authorization"];
            assert!(header.is_sensitive());
            assert!(
                header
                    == if path == "/42" {
                        "Bearer mock-second"
                    } else {
                        "Bearer mock-first"
                    }
            );
            observed
                .borrow_mut()
                .push((method.to_owned(), path.to_owned()));
            mock.request(method, path, body, limit)
        },
        || {
            let mut ledger = Memory::default();
            let w = work(1);
            let checks = std::cell::Cell::new(0);
            let mut call = |token, uploader| {
                deposit(
                    Access {
                        origin: "https://zenodo.org",
                        token,
                    },
                    uploader,
                    &w,
                    b"pdf",
                    b"zip",
                    &mut ledger,
                    &|_| {
                        checks.set(checks.get() + 1);
                        Ok(())
                    },
                )
            };
            assert!(matches!(call("mock-first", "77"), Err(Error::Uncertain(_))));
            assert_eq!(calls.borrow().len(), 11);
            assert!(matches!(call("mock-second", "78"), Err(Error::Conflict(_))));
            assert_eq!(calls.borrow().len(), 11);
            for _ in 0..2 {
                assert_eq!(call("mock-second", "77").unwrap(), "10.5281/zenodo.42");
            }
            assert_eq!(checks.get(), 7);
            assert_eq!(calls.borrow()[11..], [("GET".to_owned(), "/42".to_owned())]);
            assert!(!ledger.0.unwrap().to_string().contains("mock-"));
        },
    );
}

#[test]
fn account_and_original_owner_are_required_before_a_resumed_write() {
    let w = work(1);
    let mut h = Mock {
        reject: 2,
        ..Default::default()
    };
    let mut ledger = Memory::default();
    for uploader in ["", "0", "077", "+77", "77 ", "18446744073709551616"] {
        assert!(matches!(
            run(
                uploader,
                &w,
                b"pdf",
                b"zip",
                &mut ledger,
                &|_| Ok(()),
                &mut h
            ),
            Err(Error::Invalid(_))
        ));
    }
    assert_eq!(h.writes, 0);
    assert!(ledger.0.is_none());
    assert!(matches!(
        attempt(&w, &mut ledger, &mut h),
        Err(Error::Rejected(422))
    ));
    assert_eq!(h.writes, 2);
    h.draft.as_object_mut().unwrap().remove("parent");
    assert!(attempt(&w, &mut ledger, &mut h).is_err());
    h.draft["parent"] = json!({"access":{"owned_by":{"user":"78"}}});
    assert!(attempt(&w, &mut ledger, &mut h).is_err());
    assert_eq!(h.writes, 2);
    h.draft["parent"]["access"]["owned_by"]["user"] = json!("77");
    assert_eq!(
        attempt(&w, &mut ledger, &mut h).unwrap(),
        "10.5281/zenodo.42"
    );
}

#[test]
fn public_record_may_redact_owner_but_must_not_contradict_it() {
    let w = work(1);
    let mut h = Mock {
        timeout: 7,
        ..Default::default()
    };
    let mut ledger = Memory::default();
    assert!(matches!(
        attempt(&w, &mut ledger, &mut h),
        Err(Error::Uncertain(_))
    ));
    h.draft["parent"]["access"]["owned_by"]["user"] = json!(78);
    assert!(matches!(
        attempt(&w, &mut ledger, &mut h),
        Err(Error::Uncertain(_))
    ));
    h.draft.as_object_mut().unwrap().remove("parent");
    assert_eq!(
        attempt(&w, &mut ledger, &mut h).unwrap(),
        "10.5281/zenodo.42"
    );
    assert_eq!(h.writes, 7);
}

#[test]
fn no_replay_without_a_definite_rejection_and_identical_request() {
    let w = work(1);
    let mut h = Mock {
        reject: 1,
        ..Default::default()
    };
    let mut ledger = Memory::default();
    assert!(matches!(
        attempt(&w, &mut ledger, &mut h),
        Err(Error::Rejected(422))
    ));
    let initial = ledger.0.unwrap();
    for (key, value) in [
        ("http_status", json!(503)),
        ("http_status", json!(408)),
        ("http_status", Value::Null),
        ("request_sha256", json!("0".repeat(64))),
    ] {
        let mut job = initial.clone();
        job["steps"]["create"][key] = value;
        assert!(attempt(&w, &mut Memory(Some(job)), &mut h).is_err());
        assert_eq!(h.writes, 1);
    }
}

#[derive(Default, Clone)]
pub(crate) struct LostPublish(std::sync::Arc<std::sync::Mutex<(Mock, usize)>>);

#[test]
fn version_update_recovers_publication_on_the_original_parent() {
    let mut w = work(1);
    let first = operation_key(&w).unwrap();
    w["current_version"] = json!(2);
    w["previous_record"] = json!("41");
    w["parent_record"] = json!("40");
    assert_ne!(first, operation_key(&w).unwrap());
    let mut ledger = Memory::default();
    let mut h = Mock {
        timeout: 8,
        ..Mock::default()
    };
    assert!(matches!(
        attempt(&w, &mut ledger, &mut h),
        Err(Error::Uncertain(_))
    ));
    assert_eq!(h.writes, 8);
    assert_eq!(h.draft["parent"]["id"], "40");
    h.draft["parent"]["id"] = json!("99");
    assert!(attempt(&w, &mut ledger, &mut h).is_err());
    h.draft["parent"]["id"] = json!("40");
    assert_eq!(
        attempt(&w, &mut ledger, &mut h).unwrap(),
        "10.5281/zenodo.42"
    );
    assert_eq!(h.writes, 8);
}

impl LostPublish {
    pub(crate) fn counts(&self) -> (usize, usize) {
        let server = self.0.lock().unwrap();
        (server.0.writes, server.1)
    }
    pub(crate) fn send(&self, req: reqwest::blocking::Request, limit: usize) -> Result<Vec<u8>> {
        let mut server = self.0.lock().unwrap();
        server.0.timeout = 7;
        let method = req.method().as_str();
        let path = req
            .url()
            .as_str()
            .strip_prefix("https://sandbox.zenodo.org/api/records")
            .unwrap();
        if server.0.writes == 7 {
            assert_eq!((method, path), ("GET", "/42"));
        }
        server.1 += 1;
        let answer = server.0.request(
            method,
            path,
            req.body().and_then(|b| b.as_bytes()).unwrap_or_default(),
            limit,
        )?;
        if path == "/42" {
            return Ok(String::from_utf8(answer)
                .unwrap()
                .replace("10.5281/", "10.5072/")
                .into_bytes());
        }
        Ok(answer)
    }
}

#[test]
fn draft_offload_never_forwards_authorization_or_redirects_mutations() {
    use reqwest::header::{HeaderMap, LOCATION};
    let path = "/42/draft/files/paper.pdf/content";
    let mut headers = HeaderMap::new();
    assert!(http::offload("GET", path, &headers).is_none());
    for url in [
        "https://zenodo-download.cern.ch/a/data?stub",
        "https://zenodo-download-test.cern.ch/b/data?stub",
    ] {
        headers.insert(LOCATION, url.parse().unwrap());
        let request = http::offload("GET", path, &headers).unwrap();
        assert_eq!(request.method(), "GET");
        assert_eq!(request.url().as_str(), url);
        assert!(request.body().is_none());
        assert!(request.headers().is_empty());
        for (method, other) in [
            ("PUT", path),
            ("POST", "/42/draft/actions/publish"),
            ("GET", "/42/draft"),
        ] {
            assert!(http::offload(method, other, &headers).is_none());
        }
    }
    for url in [
        "https://user@zenodo-download.cern.ch/data",
        "https://zenodo-download.cern.ch:8888/data",
        "http://zenodo-download.cern.ch/data",
        "https://zenodo-download.cern.ch.example.invalid/data",
        "https://zenodo-download.cern.ch/data#fragment",
        "/next",
    ] {
        headers.insert(LOCATION, url.parse().unwrap());
        assert!(http::offload("GET", path, &headers).is_none());
    }
}

#[test]
fn publisher_is_part_of_every_submitted_draft() {
    let w = work(1);
    let mut h = Mock::default();
    attempt(&w, &mut Memory::default(), &mut h).unwrap();
    assert_eq!(h.draft["metadata"]["publisher"], "Zenodo");
    let expected = metadata::draft(&w, &operation_key(&w).unwrap()).unwrap();
    h.draft["metadata"]["publisher"] = json!("other");
    assert!(metadata::verify(&h.draft, &expected, &w, 42, true).is_err());
}

#[test]
fn publisher_repair_is_limited_to_the_original_rejected_publication() {
    let w = work(1);
    let mut ledger = Memory::default();
    let mut server = Mock {
        reject: 7,
        ..Default::default()
    };
    assert!(matches!(
        attempt(&w, &mut ledger, &mut server),
        Err(Error::Rejected(422))
    ));
    let mut old = metadata::draft(&w, &operation_key(&w).unwrap()).unwrap();
    old["metadata"].as_object_mut().unwrap().remove("publisher");
    server.draft["metadata"] = old["metadata"].clone();
    let mut original = ledger.0.unwrap();
    original["binding"] = json!(digest(&json!({"work":w,"draft":old,"uploader":"77"})));
    original["steps"]["publish"]["http_status"] = json!(400);
    for case in [
        "ok",
        "lost",
        "uncertain",
        "status",
        "intent",
        "wrong work",
        "owner",
        "publisher",
        "files",
        "no grant",
        "rejected again",
    ] {
        let mut h = Mock {
            draft: server.draft.clone(),
            ..Default::default()
        };
        let mut job = original.clone();
        let mut input = w.clone();
        match case {
            "lost" => h.timeout = 1,
            "uncertain" => {
                job["phase"] = json!("uncertain");
                job["steps"]["publish"]["status"] = json!("uncertain");
            }
            "status" => job["steps"]["publish"]["http_status"] = json!(422),
            "intent" => job["steps"]["publish"]["request_sha256"] = json!("1".repeat(64)),
            "wrong work" => input["title"] = json!("unapproved"),
            "owner" => h.final_owner = Some(json!(78)),
            "publisher" => h.draft["metadata"]["publisher"] = json!("other"),
            "files" => h.corrupt = true,
            "rejected again" => h.reject = 2,
            _ => {}
        }
        let mut l = Memory(Some(job));
        let check = |_: bool| {
            if case == "no grant" {
                Err(Error::Dependency("revoked"))
            } else {
                Ok(())
            }
        };
        let result = run("77", &input, b"pdf", b"zip", &mut l, &check, &mut h);
        match case {
            "ok" | "lost" => {
                if case == "lost" {
                    assert!(result.is_err());
                    assert_eq!(h.writes, 1);
                } else {
                    assert_eq!(result.unwrap(), "10.5281/zenodo.42");
                }
                assert_eq!(attempt(&w, &mut l, &mut h).unwrap(), "10.5281/zenodo.42");
                assert_eq!(h.draft["metadata"]["publisher"], "Zenodo");
                assert_eq!(h.writes, 2);
            }
            "rejected again" => {
                assert!(result.is_err());
                assert_eq!(h.writes, 2);
                l.0.as_mut().unwrap()["steps"]["publish"]["http_status"] = json!(400);
                assert!(attempt(&w, &mut l, &mut h).is_err());
                assert_eq!(h.writes, 2);
            }
            _ => {
                assert!(result.is_err(), "{case}");
                assert_eq!(h.writes, 0, "{case}");
            }
        }
    }
}
