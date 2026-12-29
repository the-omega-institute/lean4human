use anyhow::{bail, Result};
use lean4human_infra::promotion::{
    find_staged_release, hotfix_included, main_release, merged_main_pull, release_destination,
    select, smoke_staging, staging_matches, verified_digests, CommandResult, Environment,
};
use lean4human_infra::promotion_policy::ReleaseMode::{Batch, Single};
use lean4human_infra::release::{deployment_target, image_specs};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const REPO: &str = "org/example";
const STAGE: &str = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
const PROD: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
fn env(items: &[(&str, &str)]) -> Environment {
    items
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}
fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/staging-run.json")).unwrap()
}
fn pull() -> Value {
    json!({"base":{"ref":"main","repo":{"full_name":REPO},"sha":"f".repeat(40)},"head":{"ref":"release/current","repo":{"full_name":REPO},"sha":"a".repeat(40)}})
}
fn git_reply(stdout: &str, code: i32) -> Result<CommandResult> {
    Ok(CommandResult {
        stdout: stdout.into(),
        code: Some(code),
        stderr: "git diagnostic".into(),
    })
}

#[test]
fn managed_destinations_and_independent_manual_publishing() {
    let base = env(&[
        ("GITHUB_REPOSITORY", REPO),
        ("GITHUB_EVENT_NAME", "push"),
        ("GITHUB_REF", "refs/heads/dev"),
        ("CD_PROJECT", "apps"),
        ("CD_APP", "sample"),
        ("STAGING_ORG", STAGE),
        ("PRODUCTION_ORG", PROD),
    ]);
    let route = |overrides: &[(&str, &str)]| {
        let mut e = base.clone();
        e.extend(env(overrides));
        release_destination(&e)
    };
    assert_eq!(route(&[]).unwrap(), "staging");
    for reference in ["refs/heads/integration/site", "refs/heads/integration/team/one"] {
        for org in [STAGE, ""] {
            assert_eq!(
                route(&[("GITHUB_REF", reference), ("STAGING_ORG", org)]).unwrap(),
                "checks"
            );
        }
    }
    assert_eq!(
        route(&[("GITHUB_REF", "refs/heads/main")]).unwrap(),
        "production"
    );
    assert_eq!(
        route(&[("GITHUB_EVENT_NAME", "pull_request")]).unwrap(),
        "checks"
    );
    assert_eq!(
        route(&[
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("GITHUB_BASE_REF", "main")
        ])
        .unwrap(),
        "production-pr"
    );
    for bad in [
        [("STAGING_ORG", PROD)],
        [("STAGING_ORG", "")],
        [("GITHUB_REF", "refs/tags/dev")],
        [("GITHUB_REF", "refs/heads/integration/")],
        [("GITHUB_REF", "refs/heads/Integration/site")],
        [("GITHUB_REF", "refs/heads/feature/site")],
        [("GITHUB_REF", "refs/tags/integration/site")],
    ] {
        assert!(route(&bad).is_err())
    }
    let mut dispatch = base;
    dispatch.extend(env(&[
        ("GITHUB_EVENT_NAME", "workflow_dispatch"),
        ("MANUAL_PROJECT", "apps"),
        ("MANUAL_APP", "sample"),
    ]));
    for (branch, org, app, expected) in [
        ("dev", STAGE, "sample", Some("staging")),
        ("integration/site", STAGE, "sample", None),
        ("integration/site", PROD, "sample", None),
        ("main", PROD, "sample", Some("production")),
        ("dev", PROD, "sample", None),
        ("main", STAGE, "sample", None),
        ("dev", "", "sample", None),
        ("dev", PROD, "separate", Some("manual")),
        (
            "main",
            "dddddddd-dddd-dddd-dddd-dddddddddddd",
            "sample",
            Some("manual"),
        ),
    ] {
        dispatch.extend(env(&[
            ("GITHUB_REF", &format!("refs/heads/{branch}")),
            ("MANUAL_ORG", &org.to_uppercase()),
            ("MANUAL_APP", app),
        ]));
        assert_eq!(release_destination(&dispatch).ok(), expected)
    }
}

#[test]
fn main_releases_require_exact_repository_branch_and_merged_sha() {
    let mut pr = pull();
    assert_eq!(main_release(REPO, &pr).unwrap(), Batch);
    pr["head"]["ref"] = json!("hotfix/feature");
    assert_eq!(main_release(REPO, &pr).unwrap(), Single);
    for (key, value) in [
        ("ref", "dev"),
        ("ref", "release/other"),
        ("ref", "hotfix/"),
        ("sha", "xxxx"),
    ] {
        let mut invalid = pr.clone();
        invalid["head"][key] = json!(value);
        assert!(main_release(REPO, &invalid).is_err());
    }
    pr["head"]["repo"]["full_name"] = json!("fork/example");
    assert!(main_release(REPO, &pr).is_err());
    let sha = "e".repeat(40);
    pr = pull();
    pr["merged_at"] = json!("2026-12-12");
    pr["merge_commit_sha"] = json!(sha);
    assert_eq!(
        merged_main_pull(REPO, &sha, &json!([pull(), pr])).unwrap(),
        &pr
    );
    for list in [json!([]), json!([pull()]), json!([pr, pr])] {
        assert!(merged_main_pull(REPO, &sha, &list).is_err())
    }
    assert!(merged_main_pull(REPO, &"d".repeat(40), &json!([pr])).is_err());
}

#[test]
fn single_release_applies_the_pr_base_delta_to_the_staged_tree() {
    let sha = "c".repeat(40);
    let dev = "a".repeat(40);
    let tree = "d".repeat(40);
    let base = "f".repeat(40);
    for (tree_matches, code, expected) in [
        (true, 0, Some(true)),
        (false, 0, Some(false)),
        (true, 1, Some(false)),
        (true, 128, None),
    ] {
        let mut calls = Vec::new();
        let result = staging_matches(Single, &sha, &base, &sha, &tree, &dev, &mut |cmd, args| {
            assert_eq!(cmd, "git");
            calls.push(args.join(" "));
            if args[0] == "rev-parse" {
                git_reply(&tree, 0)
            } else {
                git_reply(if tree_matches { &tree } else { &sha }, code)
            }
        });
        assert_eq!(result.ok(), expected);
        assert_eq!(
            calls,
            [
                format!("rev-parse {dev}^{{tree}}"),
                format!("merge-tree --write-tree --merge-base={base} {dev} {sha}")
            ]
        );
    }
    assert!(hotfix_included("bad", &dev, &base, &mut |_, _| panic!(
        "invalid input invoked Git"
    ))
    .is_err());
}

#[test]
fn batch_proves_the_frozen_sha_and_merge_inputs() {
    let base = "f".repeat(40);
    let source = "a".repeat(40);
    let candidate = "e".repeat(40);
    let tree = "b".repeat(40);
    assert!(!staging_matches(
        Batch,
        &source,
        &base,
        &candidate,
        &tree,
        &candidate,
        &mut |_, _| panic!()
    )
    .unwrap());
    assert!(staging_matches(
        Batch,
        &source,
        &base,
        &candidate,
        &tree,
        &source,
        &mut |_, args| {
            assert_eq!(
                args,
                [
                    "rev-parse",
                    "--quiet",
                    "--verify",
                    &format!("{source}^{{tree}}")
                ]
            );
            git_reply(&tree, 0)
        }
    )
    .unwrap());
    for (ancestor, delta, expected) in [
        (false, json!({}), Some(false)),
        (true, json!({}), None),
        (
            true,
            json!({"web":false,"api":false,"spec":false}),
            Some(true),
        ),
        (
            true,
            json!({"web":true,"api":false,"spec":false}),
            Some(false),
        ),
        (
            true,
            json!({"web":false,"api":true,"spec":false}),
            Some(false),
        ),
        (
            true,
            json!({"web":false,"api":false,"spec":true}),
            Some(false),
        ),
    ] {
        let result = staging_matches(
            Batch,
            &source,
            &base,
            &candidate,
            &tree,
            &source,
            &mut |cmd, args| match (cmd, args[0]) {
                ("git", "rev-parse") => git_reply(&candidate, 0),
                ("git", "merge-base") => {
                    assert_eq!(args, ["merge-base", "--is-ancestor", &source, &candidate]);
                    git_reply("", if ancestor { 0 } else { 1 })
                }
                ("bash", ".chrono-harness/ci/app-jobs.sh") => {
                    assert_eq!(args[1..], [source.as_str(), candidate.as_str()]);
                    git_reply(&delta.to_string(), 0)
                }
                _ => panic!("unexpected invocation {cmd} {args:?}"),
            },
        );
        assert_eq!(result.ok(), expected);
    }
}

#[test]
fn trusted_run_and_artifact_match_each_other_and_candidate() {
    let data = fixture();
    let lookup = |artifact: &Value, run: &Value, accept| {
        find_staged_release(
            REPO,
            |path| {
                if path.starts_with("actions/artifacts?") {
                    Ok(json!({"artifacts":[artifact]}))
                } else {
                    assert_eq!(path, "actions/runs/101");
                    Ok(run.clone())
                }
            },
            |_| Ok(accept),
        )
    };
    let artifact = &data["artifact"];
    let run = &data["run"];
    assert_eq!(
        lookup(artifact, run, true).unwrap(),
        (artifact.clone(), run.clone())
    );
    let mut dispatch = run.clone();
    dispatch["event"] = json!("workflow_dispatch");
    assert!(lookup(artifact, &dispatch, true).is_ok());
    for (key, value) in [
        ("event", json!("pull_request")),
        ("status", json!("queued")),
        ("conclusion", json!("failure")),
        ("head_branch", json!("main")),
        ("head_sha", json!("b".repeat(40))),
        ("id", json!(2)),
        ("head_repository", json!({"full_name":"fork/other"})),
        ("path", json!("other.yml")),
    ] {
        let mut bad = run.clone();
        bad[key] = value;
        assert!(lookup(artifact, &bad, true).is_err());
    }
    for (pointer, value) in [
        ("/name", json!("wrong")),
        ("/expired", json!(true)),
        ("/workflow_run/head_branch", json!("main")),
    ] {
        let mut bad = artifact.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(lookup(&bad, run, true).is_err());
    }
    assert!(lookup(artifact, run, false).is_err());
}

#[test]
fn paginated_lookup_handles_concurrency_and_recovers_after_http_failure() {
    let start = Instant::now();
    let mut elapsed = Vec::new();
    let data = fixture();
    let mut expired = data["artifact"].clone();
    expired["expired"] = json!(true);
    let page1 = json!({"artifacts":vec![expired;100]});
    let query = |index: usize, outage: bool| -> Result<Duration> {
        let mut artifact = data["artifact"].clone();
        let mut run = data["run"].clone();
        let sha = format!("{index:040x}");
        run["id"] = json!(index + 200);
        run["head_sha"] = json!(sha);
        artifact["workflow_run"]["id"] = json!(index + 200);
        artifact["workflow_run"]["head_sha"] = json!(sha);
        let mut reads = 0;
        let start = Instant::now();
        let result = find_staged_release(
            REPO,
            |path| {
                reads += 1;
                match reads {
                    1 => {
                        assert!(path.ends_with("&page=1"));
                        Ok(page1.clone())
                    }
                    2 => {
                        assert!(path.ends_with("&page=2"));
                        if outage {
                            bail!("HTTP 503")
                        }
                        Ok(json!({"artifacts":[artifact]}))
                    }
                    3 => {
                        assert_eq!(path, format!("actions/runs/{}", index + 200));
                        Ok(run.clone())
                    }
                    _ => panic!("unexpected GitHub request"),
                }
            },
            |commit| Ok(commit == sha),
        );
        if outage {
            assert_eq!(reads, 2)
        } else {
            assert_eq!(reads, 3)
        }
        assert_eq!(result?, (artifact, run));
        Ok(start.elapsed())
    };
    assert_eq!(query(0, true).unwrap_err().to_string(), "HTTP 503");
    for group in 0..32 {
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|j| scope.spawn(move || query(group * 8 + j, false)))
                .collect();
            elapsed.extend(
                workers
                    .into_iter()
                    .map(|worker| worker.join().unwrap().unwrap()),
            );
        });
    }
    elapsed.sort();
    let p95 = elapsed[243];
    eprintln!(
        "256 samples, concurrency 8, 101 artifacts, 3 reads/sample, window {:?}, p95 {p95:?}",
        start.elapsed()
    );
    assert!(p95 <= Duration::from_millis(50), "P95 exceeded 50ms");
}

#[test]
fn staged_smoke_reads_only_the_origin_and_requires_all_three_routes() {
    let origin = "https://stage.example";
    let config =
        json!({"name":"Sample","layout":"workspace","permissionNamespace":"sample","theme":"nyx"});
    let routes = [
        (format!("{origin}/"), "<div id=\"root\"></div>".into()),
        (format!("{origin}/api/app"), config.to_string()),
        (
            format!("{origin}/api/v1/threads?space=public"),
            json!({"threads":[],"nextCursor":null}).to_string(),
        ),
    ];
    let check = |broken: Option<(usize, &str)>| {
        let mut i = 0;
        smoke_staging(origin, &config, |url| {
            let (expected, body) = &routes[i];
            assert_eq!(url, expected);
            let index = i;
            i += 1;
            Ok(match broken {
                Some((skip, bad)) if index == skip => bad.into(),
                _ => body.to_string(),
            })
        })
    };
    check(None).unwrap();
    for broken in [(0, "503"), (1, "{}"), (2, "{}"), (2, r#"{"threads":[]}"#)] {
        assert!(check(Some(broken)).is_err())
    }
    for origin in [
        "http://stage.example",
        "https://stage.example/",
        "https://stage.example/x",
    ] {
        assert!(smoke_staging(origin, &config, |_| panic!("invalid origin requested")).is_err());
    }
    assert!(smoke_staging(origin, &config, |_| bail!("HTTP 503")).is_err());
}

#[test]
fn receipt_binds_original_digests_and_verification_identity() {
    let sha = "a".repeat(40);
    let tree = "b".repeat(40);
    let env = env(&[
        ("GITHUB_REPOSITORY", REPO),
        ("CD_PROJECT", "apps"),
        ("CD_APP", "sample"),
        ("CD_ORG", PROD),
        ("STAGING_CD_ORG", STAGE),
        ("SOURCE_RUN", "101"),
        ("SOURCE_ATTEMPT", "2"),
        ("SOURCE_SHA", &sha),
        ("SOURCE_TREE", &tree),
    ]);
    let digests = json!({"web":format!("sha256:{}","c".repeat(64)),"api":format!("sha256:{}","d".repeat(64))});
    let mkmanifest = |org| {
        let t = deployment_target(REPO, "apps", "sample", org).unwrap();
        image_specs(&t, &digests).unwrap().0
    };
    let receipt = json!({"repository":REPO,"sha":sha,"tree":tree,"run":"101","attempt":"2","manifest":mkmanifest(STAGE)});
    assert_eq!(verified_digests(&env, &receipt).unwrap(), digests);
    for key in ["repository", "sha", "tree", "run", "attempt", "manifest"] {
        let mut bad = receipt.clone();
        bad[key] = if key == "manifest" {
            mkmanifest(PROD)
        } else {
            json!("bad")
        };
        assert!(verified_digests(&env, &bad).is_err());
    }
    let mut changed = receipt;
    changed["manifest"]["services"]["sample-web"]["image"] = json!(format!(
        "ghcr.io/other/web@{}",
        digests["web"].as_str().unwrap()
    ));
    assert!(verified_digests(&env, &changed).is_err());
}

#[test]
fn selector_emits_run_identity_and_checks_the_proposed_merge_parents() {
    let sha = "e".repeat(40);
    let tree = "b".repeat(40);
    let source = "a".repeat(40);
    let env = env(&[("GITHUB_REPOSITORY", REPO), ("GITHUB_SHA", &sha)]);
    let data = fixture();
    let actual_base = "9".repeat(40);
    let test = |is_pr: bool, branch: &str, head: &str| {
        let mut pr = pull();
        pr["head"]["ref"] = json!(branch);
        select(
            &env,
            is_pr.then_some(&pr),
            |path| {
                if path == format!("commits/{sha}/pulls?per_page=100") {
                    let mut merged = pr.clone();
                    merged["merge_commit_sha"] = json!(sha);
                    merged["merged_at"] = json!("2026-12-12");
                    Ok(json!([merged]))
                } else if path.contains("artifacts?") {
                    Ok(json!({"artifacts":[data["artifact"]]}))
                } else {
                    assert_eq!(path, "actions/runs/101");
                    Ok(data["run"].clone())
                }
            },
            &mut |cmd, args| {
                assert_eq!(cmd, "git");
                if args == ["rev-parse", &format!("{sha}^2")] {
                    git_reply(head, 0)
                } else if args == ["rev-parse", &format!("{sha}^1")] {
                    git_reply(&actual_base, 0)
                } else if args == ["rev-parse", "refs/remotes/origin/dev^{commit}"] {
                    git_reply(&source, 0)
                } else if args.first() == Some(&"merge-tree") {
                    assert_eq!(
                        args,
                        [
                            "merge-tree",
                            "--write-tree",
                            &format!("--merge-base={actual_base}"),
                            &source,
                            &sha
                        ]
                    );
                    git_reply(&tree, 0)
                } else {
                    assert!(args.last().unwrap().ends_with("^{tree}"));
                    git_reply(&tree, 0)
                }
            },
        )
    };
    for is_pr in [true, false] {
        for (branch, mode) in [("release/current", "batch"), ("hotfix/one", "single")] {
            let result = test(is_pr, branch, &source).unwrap();
            assert_eq!(
            result,
            format!(
                "mode={mode}\nbase={actual_base}\nartifact=42\nrun=101\nattempt=2\nsha={source}\ntree={tree}\n"
            )
        );
        }
    }
    assert!(test(true, "hotfix/one", &sha).is_err());
}
