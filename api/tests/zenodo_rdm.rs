use super::*;
use std::io::{self, Cursor, Read};

pub(crate) fn fixture(bytes: &[u8]) -> Original {
    Original {
        url: format!("https://cdn.unidrop.io/mock/lean4human/{}", sha(bytes)),
        size: bytes.len(),
        sha256: sha(bytes),
    }
}

fn fixture_bytes(url: &str) -> Vec<u8> {
    assert_eq!(url, fixture(b"pdf").url, "unexpected CDN object");
    b"pdf".to_vec()
}

#[test]
fn one_pass_and_bounded_reads_even_with_a_large_destination() {
    struct Source {
        remaining: usize,
        max_read: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl Read for Source {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.max_read
                .fetch_max(buf.len(), std::sync::atomic::Ordering::Relaxed);
            let n = self.remaining.min(buf.len());
            buf[..n].fill(7);
            self.remaining -= n;
            Ok(n)
        }
    }
    let mut out = [0; 64 * 1024];
    for size in [8192, 30 * 1024 * 1024] {
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        for _ in 0..size / 8192 {
            digest.update(&[7; 8192]);
        }
        let file = Original {
            sha256: digest
                .finish()
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            size,
            url: String::new(),
        };
        let max_read = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = Source {
            remaining: size,
            max_read: max_read.clone(),
        };
        let start = std::time::Instant::now();
        let mut reader = http::Checked::new(Box::new(source), &file);
        assert_eq!(max_read.load(std::sync::atomic::Ordering::Relaxed), 0);
        let mut delivered = 0;
        loop {
            let n = reader.read(&mut out).unwrap();
            if n == 0 {
                break;
            }
            assert!(out[..n].iter().all(|&b| b == 7));
            delivered += n;
        }
        let peak = max_read.load(std::sync::atomic::Ordering::Relaxed);
        println!(
            "RDM source bytes {size}, largest read {peak}, elapsed {:?}",
            start.elapsed()
        );
        assert_eq!(delivered, size);
        assert!(peak <= 8192);
    }
}

#[test]
fn final_chunk_is_withheld_on_digest_size_or_read_failure() {
    let expected = fixture(b"pdf");
    for bytes in [b"pd".as_slice(), b"pdfx", b"pdX"] {
        let mut reader = http::Checked::new(Box::new(Cursor::new(bytes)), &expected);
        let mut out = [0u8; 2];
        assert_eq!(reader.read(&mut out).unwrap(), 2);
        assert_eq!(&out, b"pd");
        assert!(reader.read(&mut out).is_err());
    }
    struct Failure;
    impl Read for Failure {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::ConnectionReset.into())
        }
    }
    let mut reader = http::Checked::new(Box::new(Cursor::new(b"pdf").chain(Failure)), &expected);
    assert!(reader.read(&mut [0u8; 3]).is_err());
}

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
    reads: Vec<String>,
    timeout: usize,
    reject: usize,
    rejection_status: Option<u16>,
    readable_on_put: bool,
    corrupt: bool,
    changed: bool,
    hide: bool,
    foreign: bool,
    extra_file: bool,
    create_owner: Option<Value>,
    final_owner: Option<Value>,
}
fn list(status: &str) -> Value {
    json!({"enabled":true,"entries":[{"key":"paper.pdf","size":3,"status":status}]})
}
impl Transport for Mock {
    fn source(&mut self, file: &Original) -> Result<Reader> {
        Ok(Box::new(Cursor::new(fixture_bytes(&file.url))))
    }
    fn send(&mut self, m: &str, p: &str, b: Payload<'_>, limit: usize) -> Result<Reader> {
        let mut bytes = Vec::new();
        let body = match b {
            Payload::Json(data) => data,
            Payload::File(mut stream) => {
                stream
                    .read_to_end(&mut bytes)
                    .map_err(|_| Error::Uncertain("lost upload"))?;
                &bytes
            }
        };
        Ok(Box::new(Cursor::new(self.request(m, p, body, limit)?)))
    }
}
impl Mock {
    fn request(&mut self, m: &str, p: &str, b: &[u8], limit: usize) -> Result<Vec<u8>> {
        if m == "GET" {
            self.reads.push(p.to_owned());
        } else {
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
                    meta["creators"].as_array().unwrap().last().unwrap()["person_or_org"]["type"],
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
                    json!([{"key":"paper.pdf"}])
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
            ("POST", "/42/draft/files/paper.pdf/commit") => list("completed")["entries"][0].clone(),
            ("GET", "/42/draft/files") => {
                let mut files = list("completed");
                if self.extra_file {
                    files["entries"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"key":"source.zip","size":3,"status":"completed"}));
                }
                files
            }
            ("GET", "/42/draft/files/paper.pdf/content") => {
                assert_eq!(limit, 3);
                return Ok(if self.corrupt { b"bad" } else { b"pdf" }.to_vec());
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
    run("77", w, &fixture(b"pdf"), l, &|_| Ok(()), h)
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
    assert_eq!(h.writes, 5);
}

#[test]
fn acknowledged_put_recovers_only_the_original_readable_bytes() {
    let w = work(1);
    let mut h = Mock {
        timeout: 3,
        ..Default::default()
    };
    let mut ledger = Memory::default();
    assert!(attempt(&w, &mut ledger, &mut h).is_err());
    let mut original = ledger.0.unwrap();
    original["steps"]["put_pdf"]["response_sha256"] =
        json!(sha(list("completed")["entries"][0].to_string().as_bytes()));
    for fail in ["request", "bytes", "owner", "receipt", ""] {
        let mut l = Memory(Some(original.clone()));
        let mut server = Mock {
            draft: h.draft.clone(),
            ..Default::default()
        };
        match fail {
            "request" => {
                l.0.as_mut().unwrap()["steps"]["put_pdf"]["request_sha256"] = json!("0".repeat(64))
            }
            "receipt" => l.0.as_mut().unwrap()["steps"]["put_pdf"]["response_sha256"] = Value::Null,
            "owner" => server.final_owner = Some(json!(78)),
            "bytes" => server.corrupt = true,
            _ => {}
        }
        let result = attempt(&w, &mut l, &mut server);
        if fail.is_empty() {
            assert_eq!(result.unwrap(), "10.5281/zenodo.42");
            assert_eq!(server.writes, 2);
            assert!(attempt(&w, &mut l, &mut server).is_ok());
            assert_eq!(server.writes, 2);
        } else {
            assert!(result.is_err(), "{fail}");
            assert_eq!(server.writes, 0, "{fail}");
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
            assert_eq!(h.writes, 5);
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
    for stop in 1..=5 {
        let w = work(1);
        let (mut l, mut h) = (Memory::default(), Mock::default());
        let calls = std::cell::Cell::new(0);
        let check = |publishing| {
            calls.set(calls.get() + 1);
            assert_eq!(publishing, calls.get() == 5);
            ensure(calls.get() != stop, "withdrawn")
        };
        assert!(run("77", &w, &fixture(b"pdf"), &mut l, &check, &mut h).is_err());
        assert_eq!(h.writes, stop - 1);
        attempt(&w, &mut l, &mut h).unwrap();
        assert_eq!(h.writes, 5);
    }
}
#[test]
fn uncertain_write_survives_restart_without_resend() {
    for timeout in 1..=5 {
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
        if timeout == 5 {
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
        ("/source/bytes", json!(0)),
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
        Mock {
            extra_file: true,
            ..Default::default()
        },
    ] {
        let mut h = h;
        let mut l = Memory::default();
        let w = work(1);
        for _ in 0..2 {
            assert!(attempt(&w, &mut l, &mut h).is_err());
            assert_eq!(h.writes, 4);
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
        assert_eq!(h.writes, 5);
    }
    h.foreign = false;
    assert_eq!(
        attempt(&work(1), &mut l, &mut h).unwrap(),
        "10.5281/zenodo.42"
    );
    assert_eq!(h.writes, 5);
}
#[test]
fn definite_rejection_only_allows_the_exact_same_request() {
    for (reject, status) in (1..=5).flat_map(|step| [(step, 422), (step, 401)]) {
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
        assert_eq!(h.writes, 6);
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
    for fail in 1..=11 {
        let mut l = Loss {
            store: Memory::default(),
            fail,
            saves: 0,
        };
        let mut h = Mock::default();
        let w = work(1);
        assert!(run("77", &w, &fixture(b"pdf"), &mut l, &|_| Ok(()), &mut h).is_err());
        let first = h.writes;
        assert_eq!(first, (fail / 2).min(5));
        let next = attempt(&w, &mut l.store, &mut h);
        if fail % 2 == 0 && fail <= 8 {
            assert!(matches!(next, Err(Error::Uncertain(_))));
            assert_eq!(h.writes, first);
        } else {
            assert!(next.is_ok(), "{fail} {next:?}");
            assert_eq!(h.writes, 5);
        }
    }
}
#[test]
fn unsegmented_deposit_checks_the_normalized_registry_name_and_recovers_once() {
    for name in ["paper-author", "星河", "Zhao Ling", "de la Cruz"] {
        let mut w = work(1);
        w["authors"][0]["name"] = json!(name);
        w["creators"][0]["person_or_org"] = json!({"type":"personal","family_name":name});
        let key = operation_key(&w).unwrap();
        let expected = metadata::preview(&w, &key).unwrap();
        let person = &expected["metadata"]["creators"][0]["person_or_org"];
        assert_eq!(person, &w["creators"][0]["person_or_org"]);
        assert_eq!(expected, metadata::draft(&w, &key).unwrap());
        let mut h = Mock {
            timeout: 5,
            hide: true,
            ..Default::default()
        };
        let mut l = Memory::default();
        assert!(attempt(&w, &mut l, &mut h).is_err());
        assert_eq!(h.writes, 5);
        h.hide = false;
        h.draft["metadata"]["creators"][0]["person_or_org"]["name"] = json!(name);
        assert_eq!(attempt(&w, &mut l, &mut h).unwrap(), "10.5281/zenodo.42");
        assert_eq!(h.writes, 5);
        h.draft["metadata"]["creators"][0]["person_or_org"]["name"] = json!(format!("{name}, "));
        assert!(metadata::verify(&h.draft, &expected, &w, 42, true).is_err());
    }
}

#[test]
fn same_display_name_binds_each_identifier_to_its_position() {
    let mut w = work(1);
    for (i, id) in ["0000-0002-1825-0097", "0000-0001-5109-3700"]
        .iter()
        .enumerate()
    {
        if i == 1 {
            w["authors"].as_array_mut().unwrap().insert(1, Value::Null);
            w["creators"].as_array_mut().unwrap().insert(1, Value::Null);
        }
        w["authors"][i] = json!({"name":"星河","orcid":id});
        w["creators"][i] = json!({"person_or_org":{"type":"personal","family_name":"星河",
            "identifiers":[{"scheme":"orcid","identifier":id}]}});
    }
    let expected = metadata::draft(&w, &operation_key(&w).unwrap()).unwrap();
    let mut h = Mock::default();
    attempt(&w, &mut Memory::default(), &mut h).unwrap();
    let mut saved = h.draft;
    metadata::verify(&saved, &expected, &w, 42, true).unwrap();
    saved["metadata"]["creators"]
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    assert!(metadata::verify(&saved, &expected, &w, 42, true).is_err());
    for id in ["0000-0002-1825-0097", "0000-0002-1825-0098"] {
        w["authors"][1]["orcid"] = json!(id);
        w["creators"][1]["person_or_org"]["identifiers"][0]["identifier"] = json!(id);
        let mut blocked = Mock::default();
        assert!(attempt(&w, &mut Memory::default(), &mut blocked).is_err());
        assert_eq!(blocked.writes, 0);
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
            &fixture(b"pdf"),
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
    assert_eq!(one.writes, 5);
    assert_eq!(ledger.0.len(), 2);
}

#[test]
fn ambiguous_create_acknowledgement_is_read_only_on_replay() {
    struct Malformed(usize);
    impl Transport for Malformed {
        fn source(&mut self, _: &Original) -> Result<Reader> {
            panic!("unexpected CDN read")
        }
        fn send(&mut self, method: &str, path: &str, _: Payload<'_>, _: usize) -> Result<Reader> {
            self.0 += 1;
            assert_eq!((method, path), ("POST", ""));
            Ok(Box::new(Cursor::new(b"not-json private response")))
        }
    }
    let mut http = Malformed(0);
    let mut ledger = Memory::default();
    for _ in 0..2 {
        let e = run(
            "77",
            &work(1),
            &fixture(b"pdf"),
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
    use super::http::{Checked, Client, RDM};
    use super::{fixture, Cursor, Payload};
    use reqwest::header;
    #[test]
    fn constructs_requests_offline_no_credentials_in_diagnostics_or_url() {
        let fake = "mock-only-1234";
        let c = Client::new(fake, "https://zenodo.org").unwrap();
        for (method, path, body, accept) in [
            ("POST", "", b"{}".as_slice(), RDM),
            (
                "PUT",
                "/42/draft/files/paper.pdf/content",
                b"pdf",
                "application/json",
            ),
            ("GET", "/42/draft/files/paper.pdf/content", b"", "*/*"),
            ("GET", "/42", b"", RDM),
            ("POST", "/42/draft/actions/publish", b"", RDM),
        ] {
            let payload = if method == "PUT" {
                Payload::File(Box::new(Checked::new(
                    Box::new(Cursor::new(body)),
                    &fixture(body),
                )))
            } else {
                Payload::Json(body)
            };
            let req = c.build(method, path, payload).unwrap();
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
            assert!(c.build("GET", path, Payload::Json(&[])).is_err());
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
                assert_eq!(h.writes, if create { 1 } else { 4 });
            }
        }
    }
}

type Reply = axum::http::Response<Vec<u8>>;
type Interceptor = Box<dyn FnMut(reqwest::blocking::Request, usize) -> Result<Reply>>;
thread_local! {
    static MOCK_HTTP: std::cell::RefCell<Option<Interceptor>> = const { std::cell::RefCell::new(None) };
}

/// Install on the blocking worker executing deposit. Separate replicas can
/// capture clones of one shared mock, with no global test or network fallback.
pub(crate) fn with_mock_http<T>(
    mut handle: impl FnMut(reqwest::blocking::Request, usize) -> Result<Vec<u8>> + 'static,
    run: impl FnOnce() -> T,
) -> T {
    with_responses(move |req, limit| handle(req, limit).map(Reply::new), run)
}
fn with_responses<T>(
    handle: impl FnMut(reqwest::blocking::Request, usize) -> Result<Reply> + 'static,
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
pub(super) fn intercept(
    mut req: reqwest::blocking::Request,
    limit: usize,
) -> Result<reqwest::blocking::Response> {
    if req.method() == "PUT" && req.url().path().ends_with("/content") {
        assert!(
            req.body().unwrap().as_bytes().is_none(),
            "file PUT buffered the whole artifact"
        );
        let size = req.headers()["content-length"]
            .to_str()
            .unwrap()
            .parse::<usize>()
            .unwrap();
        let data = req
            .body_mut()
            .as_mut()
            .unwrap()
            .buffer()
            .map_err(|_| Error::Uncertain("broken stream"))?;
        assert_eq!(data.len(), size);
    }
    let response = MOCK_HTTP.with_borrow_mut(|hook| {
        hook.as_mut().expect("test requires a local RDM HTTP mock")(req, limit)
    })?;
    Ok(response.into())
}

#[test]
fn failed_reads_leave_the_put_unsent_but_a_lost_write_cannot_be_replayed() {
    for fault in [
        "cdn_504", "redirect", "partial", "short", "changed", "put_504", "draft",
    ] {
        let mut server = Mock::default();
        let mut fault_sent = false;
        let writes = std::rc::Rc::new(std::cell::Cell::new(0));
        let observed = writes.clone();
        with_responses(
            move |req, limit| {
                let error = |code: u16| {
                    axum::http::Response::builder()
                        .status(code)
                        .body(Vec::new())
                        .map_err(|_| Error::Invalid("test response"))
                };
                if req.url().host_str() == Some("cdn.unidrop.io") {
                    assert_eq!(req.method(), "GET");
                    assert!(!req.headers().contains_key("authorization"));
                    if !fault_sent {
                        fault_sent = true;
                        match fault {
                            "cdn_504" => return error(504),
                            "redirect" => return error(302),
                            "partial" => return error(206),
                            "short" => return Ok(Reply::new(b"pd".to_vec())),
                            "changed" => return Ok(Reply::new(b"bad".to_vec())),
                            _ => {}
                        }
                    }
                    return Ok(Reply::new(fixture_bytes(req.url().as_str())));
                }
                let method = req.method().as_str();
                let path = req.url().path().strip_prefix("/api/records").unwrap();
                if method != "GET" {
                    observed.set(observed.get() + 1);
                }
                if path == "/42/draft/files/paper.pdf/content" {
                    if fault == "put_504" && method == "PUT" {
                        return error(504);
                    }
                    if fault == "draft" && method == "GET" {
                        return Ok(Reply::new(b"pd".to_vec()));
                    }
                }
                let body = req.body().and_then(|b| b.as_bytes()).unwrap_or_default();
                server.request(method, path, body, limit).map(Reply::new)
            },
            || {
                let mut ledger = Memory::default();
                let submit = |ledger: &mut Memory| {
                    deposit(
                        Access {
                            token: "mock",
                            origin: "https://zenodo.org",
                        },
                        "77",
                        &work(1),
                        &fixture(b"pdf"),
                        ledger,
                        &|_| Ok(()),
                    )
                };
                assert!(submit(&mut ledger).is_err(), "{fault}");
                let job = ledger.0.as_ref().unwrap();
                match fault {
                    "changed" | "put_504" => {
                        assert_eq!(job["phase"], "uncertain");
                        assert_eq!(
                            job["steps"]["put_pdf"]["request_sha256"],
                            digest(&json!([
                                "PUT",
                                "/42/draft/files/paper.pdf/content",
                                sha(b"pdf")
                            ]))
                        );
                        assert!(matches!(submit(&mut ledger), Err(Error::Uncertain(_))));
                        assert_eq!(writes.get(), if fault == "changed" { 2 } else { 3 });
                    }
                    "draft" => {
                        assert_eq!(job["phase"], "prepared");
                        assert_eq!(writes.get(), 4);
                    }
                    _ => {
                        assert_eq!(job["phase"], "prepared");
                        assert!(job["steps"].get("put_pdf").is_none());
                        assert_eq!(writes.get(), 2);
                        assert_eq!(submit(&mut ledger).unwrap(), "10.5281/zenodo.42");
                        assert_eq!(writes.get(), 5);
                    }
                }
            },
        );
    }
}

#[test]
fn blocking_deposit_recovers_only_original_record_for_same_platform() {
    let mut mock = Mock {
        timeout: 5,
        create_owner: Some(json!("77")),
        ..Default::default()
    };
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let observed = calls.clone();
    with_mock_http(
        move |req, limit| {
            if req.url().host_str() == Some("cdn.unidrop.io") {
                assert_eq!(req.method(), "GET");
                assert!(!req.headers().contains_key("authorization"));
                assert!(!req.headers().contains_key("x-api-key"));
                return Ok(fixture_bytes(req.url().as_str()));
            }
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
                    &fixture(b"pdf"),
                    &mut ledger,
                    &|_| {
                        checks.set(checks.get() + 1);
                        Ok(())
                    },
                )
            };
            assert!(matches!(call("mock-first", "77"), Err(Error::Uncertain(_))));
            assert_eq!(calls.borrow().len(), 8);
            assert!(matches!(call("mock-second", "78"), Err(Error::Conflict(_))));
            assert_eq!(calls.borrow().len(), 8);
            for _ in 0..2 {
                assert_eq!(call("mock-second", "77").unwrap(), "10.5281/zenodo.42");
            }
            assert_eq!(checks.get(), 5);
            assert_eq!(calls.borrow()[8..], [("GET".to_owned(), "/42".to_owned())]);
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
                &fixture(b"pdf"),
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
        timeout: 5,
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
    assert_eq!(h.writes, 5);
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
        timeout: 6,
        ..Mock::default()
    };
    assert!(matches!(
        attempt(&w, &mut ledger, &mut h),
        Err(Error::Uncertain(_))
    ));
    assert_eq!(h.writes, 6);
    assert_eq!(h.draft["parent"]["id"], "40");
    h.draft["parent"]["id"] = json!("99");
    assert!(attempt(&w, &mut ledger, &mut h).is_err());
    h.draft["parent"]["id"] = json!("40");
    assert_eq!(
        attempt(&w, &mut ledger, &mut h).unwrap(),
        "10.5281/zenodo.42"
    );
    assert_eq!(h.writes, 6);
}

#[test]
fn old_draft_switches_in_place_only_before_file_initialization() {
    let w = work(1);
    let digest = operation_key(&w).unwrap();
    let mut ledger = Memory::default();
    let mut h = Mock::default();
    let checks = std::cell::Cell::new(0);
    let pause_before_init = |_: bool| {
        checks.set(checks.get() + 1);
        ensure(checks.get() == 1, "pause before file initialization")
    };
    assert!(run(
        "77",
        &w,
        &fixture(b"pdf"),
        &mut ledger,
        &pause_before_init,
        &mut h
    )
    .is_err());
    assert_eq!(h.writes, 1);
    let mut old = ledger.0.unwrap();
    old["kind"] = json!(LEGACY_KIND);
    assert_eq!(old["cursor"], 1);
    assert_eq!(old["deposit_id"], 42);

    let mut uncertain = old.clone();
    uncertain["phase"] = json!("uncertain");
    uncertain["steps"]["init"] =
        json!({"status":"uncertain","request_sha256":digest_legacy_init()});
    let mut unresolved = Memory(Some(uncertain.clone()));
    assert!(matches!(
        attempt(&w, &mut unresolved, &mut h),
        Err(Error::Uncertain(_))
    ));
    assert_eq!(unresolved.0, Some(uncertain));
    assert!(h.reads.is_empty());
    assert_eq!(h.writes, 1);

    let mut resumable = Memory(Some(old));
    assert_eq!(
        attempt(&w, &mut resumable, &mut h).unwrap(),
        "10.5281/zenodo.42"
    );
    let completed = resumable.0.unwrap();
    assert_eq!(completed["key"], digest);
    assert_eq!(completed["deposit_id"], 42);
    assert_eq!(completed["kind"], KIND);
    assert_eq!(h.writes, 5);
}

fn digest_legacy_init() -> String {
    let old_files = json!([{"key":"paper.pdf"},{"key":"source.zip"}]);
    digest(&json!([
        "POST",
        "/42/draft/files",
        sha(old_files.to_string().as_bytes())
    ]))
}

#[test]
fn uncertain_legacy_publish_reads_the_original_record_without_writing() {
    let w = work(1);
    let mut ledger = Memory::default();
    let mut h = Mock {
        timeout: 5,
        ..Default::default()
    };
    assert!(matches!(
        attempt(&w, &mut ledger, &mut h),
        Err(Error::Uncertain(_))
    ));
    let job = ledger.0.as_mut().unwrap();
    job["kind"] = json!(LEGACY_KIND);
    job["cursor"] = json!(6);
    job["steps"]["init"]["request_sha256"] = json!(digest_legacy_init());
    job["steps"]["put_source"] = json!({"status":"confirmed",
        "request_sha256":digest(&json!(["PUT", "/42/draft/files/source.zip/content", sha(b"zip")]))});
    job["steps"]["commit_source"] = json!({"status":"confirmed",
        "request_sha256":digest(&json!(["POST", "/42/draft/files/source.zip/commit", sha(&[])]))});
    h.reads.clear();
    assert_eq!(
        attempt(&w, &mut ledger, &mut h).unwrap(),
        "10.5281/zenodo.42"
    );
    assert_eq!(h.reads, ["/42"]);
    assert_eq!(h.writes, 5);
    let job = ledger.0.as_ref().unwrap();
    assert_eq!(job["kind"], LEGACY_KIND);
    assert_eq!(job["cursor"], 7);
    assert_eq!(
        attempt(&w, &mut ledger, &mut h).unwrap(),
        "10.5281/zenodo.42"
    );
    assert_eq!(h.reads, ["/42"]);
    assert_eq!(h.writes, 5);
}

impl LostPublish {
    pub(crate) fn counts(&self) -> (usize, usize) {
        let server = self.0.lock().unwrap();
        (server.0.writes, server.1)
    }
    pub(crate) fn send(&self, req: reqwest::blocking::Request, limit: usize) -> Result<Vec<u8>> {
        if req.url().host_str() == Some("cdn.unidrop.io") {
            assert_eq!(req.method(), "GET");
            assert!(!req.headers().contains_key("authorization"));
            return Ok(fixture_bytes(req.url().as_str()));
        }
        let mut server = self.0.lock().unwrap();
        server.0.timeout = 5;
        let method = req.method().as_str();
        let path = req
            .url()
            .as_str()
            .strip_prefix("https://sandbox.zenodo.org/api/records")
            .unwrap();
        if server.0.writes == 5 {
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
        reject: 5,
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
        let result = run("77", &input, &fixture(b"pdf"), &mut l, &check, &mut h);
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
