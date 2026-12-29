//! Evidence selection and staging verification for the managed Actions workflow.
use crate::promotion_policy::{self as policy, Destination, ReleaseMode};
use crate::release::{deployment_target, manifest_digests};
use anyhow::{bail, ensure, Context, Result};
use reqwest::{blocking::Client, redirect::Policy};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use url::Url;

pub type Environment = HashMap<String, String>;

// verus-boundary afa2ab28fba57cf4278f4c7d2850ea976fda0b5ab9d878264ba80deebca96cbf Reads a workflow environment variable and maps an absent optional value to the Actions empty-string convention.
fn var<'a>(env: &'a Environment, key: &str) -> &'a str {
    env.get(key).map(String::as_str).unwrap_or_default()
}

// verus-boundary f37f6a8ea7fb4bd92da151812c8cf7d79c3e9d9b286d412615e83e0bc4a47153 Decodes Actions trigger, case-sensitive integration ref and organization settings for the verified destination selector and validates manual target syntax through deployment_target.
pub fn release_destination(env: &Environment) -> Result<&'static str> {
    let get = |key| var(env, key);
    let event = get("GITHUB_EVENT_NAME");
    let dispatch = event == "workflow_dispatch";
    let prod = get("PRODUCTION_ORG");
    let stage = get("STAGING_ORG");
    let manual = get("MANUAL_ORG");
    let app = get("CD_APP");
    let project = get("CD_PROJECT");
    if dispatch {
        deployment_target(
            get("GITHUB_REPOSITORY"),
            get("MANUAL_PROJECT"),
            get("MANUAL_APP"),
            manual,
        )?;
    }
    let stage_org = stage.eq_ignore_ascii_case(manual);
    let prod_org = prod.eq_ignore_ascii_case(manual);
    let has_org = !stage.is_empty() || !prod.is_empty();
    let same_app = !app.is_empty()
        && !project.is_empty()
        && project == get("MANUAL_PROJECT")
        && app == get("MANUAL_APP");
    let route = policy::destination(
        event == "pull_request" && get("GITHUB_BASE_REF") == "main",
        event == "push",
        dispatch,
        !project.is_empty() || !app.is_empty() || has_org,
        same_app,
        has_org && (manual.is_empty() || stage_org || prod_org),
        !project.is_empty()
            && !app.is_empty()
            && !prod.is_empty()
            && !stage.is_empty()
            && !stage.eq_ignore_ascii_case(prod),
        get("GITHUB_REF")
            .strip_prefix("refs/heads/integration/")
            .is_some_and(|name| name.split('/').all(|part| !part.is_empty())),
        get("GITHUB_REF") == "refs/heads/dev",
        get("GITHUB_REF") == "refs/heads/main",
        stage_org,
        prod_org,
    );
    Ok(match route {
        Destination::ProductionPr => "production-pr", Destination::Manual => "manual",
        Destination::Checks => "checks", Destination::Staging => "staging", Destination::Production => "production",
        Destination::Invalid => bail!("Choose the configured staging organization on dev or production organization on main; configure distinct organizations, CD_PROJECT and CD_APP"),
    })
}

// verus-boundary 7a76c076e108906c94ee5c29d2be3ad41380040210ef6c1d8cc6c694e30a4a4a Decodes a required string field in the GitHub or chrono-cd JSON response.
fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .with_context(|| format!("Missing string {key}"))
}

// verus-boundary ac81a7d810921f333fee8db6a43654df23403e8e5bc4907f2c77e73fd8f7c8da Decodes GitHub PR identity and refs into verified release_mode and git_oid facts.
pub fn main_release(repository: &str, pr: &Value) -> Result<ReleaseMode> {
    let base = &pr["base"];
    let head = &pr["head"];
    let branch = field(head, "ref")?;
    policy::release_mode(base["ref"]=="main",base["repo"]["full_name"]==repository,
        head["repo"]["full_name"]==repository, policy::git_oid(field(base,"sha")?.as_bytes()) && policy::git_oid(field(head,"sha")?.as_bytes()),
        branch=="release/current", branch.strip_prefix("hotfix/").is_some_and(|suffix| !suffix.is_empty()))
        .context("Open the production PR within this repository from release/current or hotfix/<change> into main")
}

// verus-boundary 15bbe7debe60b29a8df0486e3dde61ca02bacbebea48e5ab23fbc1c32ed29e55 Locates the unique merged GitHub PR selected by merged_candidate in the commit association response.
pub fn merged_main_pull<'a>(
    repository: &str,
    candidate: &str,
    pulls: &'a Value,
) -> Result<&'a Value> {
    let mut matches = pulls
        .as_array()
        .context("Expected associated PRs")?
        .iter()
        .filter(|pr| {
            policy::merged_candidate(
                pr["merged_at"]
                    .as_str()
                    .is_some_and(|date| !date.is_empty()),
                pr["merge_commit_sha"] == candidate,
                pr["base"]["repo"]["full_name"] == repository,
                pr["base"]["ref"] == "main",
            )
        });
    let first = matches
        .next()
        .with_context(|| format!("Expected one merged main PR at {candidate}"))?;
    ensure!(
        matches.next().is_none(),
        "Multiple merged main PRs at {candidate}"
    );
    Ok(first)
}

pub struct CommandResult {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}
pub type Execute<'a> = dyn FnMut(&str, &[&str]) -> Result<CommandResult> + 'a;

// verus-boundary 709dedd6f7d9298cf1845eba954a5a675d53b353d9910a2b17f07fde7dadfe07 Starts the supplied git or registered release-input command and captures its process status, stderr and stdout.
fn execute(program: &str, args: &[&str]) -> Result<CommandResult> {
    let out = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("Starting {program}"))?;
    Ok(CommandResult {
        code: out.status.code(),
        stdout: String::from_utf8(out.stdout)?.trim().to_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

// verus-boundary 5d06abf8fa745466459f66a6843163cd866b04c4f0f9bd33ca48061bf5400a80 Translates the subprocess exit status and output into the adapter result while retaining its original diagnostic.
fn checked(result: CommandResult, operation: &str) -> Result<String> {
    ensure!(
        result.code == Some(0),
        "{operation} failed ({:?}): {}",
        result.code,
        result.stderr
    );
    Ok(result.stdout)
}

// verus-boundary 3ef32300688c9ed21fb7758de13d5af53b58d1a39b95a288e0c3148e80caf5ff Resolves the supplied Git revision using git rev-parse and returns the command output.
fn rev_parse(revision: &str, exec: &mut Execute<'_>) -> Result<String> {
    checked(exec("git", &["rev-parse", revision])?, "git rev-parse")
}

// verus-boundary adde1f33c0f108698c90d4883ae291b7b7ff59e2f45827c1486637db56dcbcd4 Runs the Git trial merge against the actual PR base and delegates tree inclusion to includes_hotfix.
pub fn hotfix_included(
    candidate: &str,
    dev: &str,
    base: &str,
    exec: &mut Execute<'_>,
) -> Result<bool> {
    ensure!(
        [candidate, dev, base]
            .iter()
            .all(|r| policy::git_oid(r.as_bytes())),
        "Invalid hotfix, dev or main base revision"
    );
    let tree = rev_parse(&format!("{dev}^{{tree}}"), exec)?;
    let result = exec(
        "git",
        &[
            "merge-tree",
            "--write-tree",
            &format!("--merge-base={base}"),
            dev,
            candidate,
        ],
    )?;
    match result.code {
        Some(code @ (0 | 1)) => Ok(policy::includes_hotfix(code, result.stdout == tree)),
        status => bail!("git merge-tree failed ({status:?}): {}", result.stderr),
    }
}

// verus-boundary 76749a19b62c09c6b8a47a73620dfe8ec44c42c13e098d9df87b70cdbcc4f435 Reports the candidate and dev revisions when the Git trial merge does not establish inclusion.
fn require_hotfix(candidate: &str, dev: &str, base: &str, exec: &mut Execute<'_>) -> Result<()> {
    ensure!(
        hotfix_included(candidate, dev, base, exec)?,
        "Sync the main hotfix into dev before deploying {candidate} (checked dev {dev})"
    );
    Ok(())
}

// verus-boundary 01726b008ad4fc5f4b9cfeca3d071e5d66adfbe75dd8204526bfc588f753061b Resolves the staged Git tree and registered endpoint delta and applies eligible_source, includes_hotfix and release_inputs_match.
pub fn staging_matches(
    mode: ReleaseMode,
    head: &str,
    base: &str,
    candidate: &str,
    candidate_tree: &str,
    source: &str,
    exec: &mut Execute<'_>,
) -> Result<bool> {
    if !policy::eligible_source(mode, head == source) {
        return Ok(false);
    }
    if mode == ReleaseMode::Single {
        return hotfix_included(candidate, source, base, exec);
    }
    ensure!(
        [source, candidate, candidate_tree]
            .iter()
            .all(|r| policy::git_oid(r.as_bytes())),
        "Invalid Git revision"
    );
    let tree = exec(
        "git",
        &[
            "rev-parse",
            "--quiet",
            "--verify",
            &format!("{source}^{{tree}}"),
        ],
    )?;
    if tree.code == Some(1) {
        return Ok(false);
    }
    if checked(tree, "git rev-parse")? == candidate_tree {
        return Ok(policy::release_inputs_match(
            true, false, false, false, false,
        ));
    }
    let ancestor = exec("git", &["merge-base", "--is-ancestor", source, candidate])?;
    if ancestor.code == Some(1) {
        return Ok(false);
    }
    checked(ancestor, "git merge-base")?;
    let delta: Value = serde_json::from_str(&checked(
        exec(
            "bash",
            &[".chrono-harness/ci/app-jobs.sh", source, candidate],
        )?,
        "release input selection",
    )?)?;
    let flag = |name: &str| {
        delta[name]
            .as_bool()
            .context("Invalid release input selection")
    };
    Ok(policy::release_inputs_match(
        false,
        true,
        flag("web")?,
        flag("api")?,
        flag("spec")?,
    ))
}

// verus-boundary 18461a36a287e476e89c3bddc2178bf75b1433eeef835344f7c14fcce653e4bc Pages the GitHub artifacts and run APIs and binds staging_artifact and staging_run to the candidate comparison.
pub fn find_staged_release(
    repository: &str,
    mut github: impl FnMut(&str) -> Result<Value>,
    mut matches: impl FnMut(&str) -> Result<bool>,
) -> Result<(Value, Value)> {
    for page in 1_u64.. {
        let response = github(&format!(
            "actions/artifacts?name=staging-verified&per_page=100&page={page}"
        ))?;
        let artifacts = response["artifacts"]
            .as_array()
            .context("Missing artifacts in GitHub response")?;
        for artifact in artifacts {
            let source = &artifact["workflow_run"];
            if !policy::staging_artifact(
                artifact["name"] == "staging-verified",
                artifact["expired"] == false,
                source["head_branch"] == "dev",
            ) {
                continue;
            }
            let id = source["id"]
                .as_u64()
                .context("Missing GitHub staging run ID")?;
            let run = github(&format!("actions/runs/{id}"))?;
            if policy::staging_run(
                run["id"] == id,
                run["head_sha"] == source["head_sha"],
                run["head_repository"]["full_name"] == repository,
                run["path"] == ".github/workflows/publish.yml",
                run["event"] == "push",
                run["event"] == "workflow_dispatch",
                run["head_branch"] == "dev",
                run["status"] == "completed",
                run["conclusion"] == "success",
            ) && matches(field(&run, "head_sha")?)?
            {
                return Ok((artifact.clone(), run));
            }
        }
        if artifacts.len() < 100 {
            break;
        }
    }
    bail!("No successful staging verification matches this candidate. Verify it on dev, then rerun promotion.")
}

// verus-boundary edc1a198e5f3bc69f4ac3c11ea7ef182c1bd7021c11d2ee924c817819786f333 Reads the three public staging routes and checks their HTTP/JSON representation through staging_origin, staging_config and public_threads.
pub fn smoke_staging(
    origin: &str,
    config: &Value,
    mut request: impl FnMut(&str) -> Result<String>,
) -> Result<()> {
    let base = Url::parse(origin)?;
    ensure!(
        policy::staging_origin(
            base.scheme() == "https",
            base.origin().ascii_serialization() == origin
        ),
        "Expected the verified HTTPS app origin"
    );
    ensure!(
        request(&format!("{origin}/"))?.contains("id=\"root\""),
        "Staging did not serve the web application"
    );
    let app: Value = serde_json::from_str(&request(&format!("{origin}/api/app"))?)?;
    let same = |key: &str| app.get(key) == config.get(key);
    ensure!(
        policy::staging_config(
            same("name"),
            same("layout"),
            same("theme"),
            same("permissionNamespace")
        ),
        "Staging /api/app differs from the published configuration"
    );
    let page: Value =
        serde_json::from_str(&request(&format!("{origin}/api/v1/threads?space=public"))?)?;
    ensure!(
        policy::public_threads(
            page["threads"].is_array(),
            page.get("nextCursor") == Some(&Value::Null),
            page["nextCursor"].is_string()
        ),
        "Staging did not serve the public thread page"
    );
    Ok(())
}

// verus-boundary a95ee3001a2bb7d76881bb3762e558e6543596b26f3cb25cd119d406b02c12c8 Reads the original receipt identity and the manifest of the scoped target through receipt_identity and manifest_digests.
pub fn verified_digests(env: &Environment, receipt: &Value) -> Result<Value> {
    let get = |key| var(env, key);
    let repository = get("GITHUB_REPOSITORY");
    let prod = get("CD_ORG");
    let staging = get("STAGING_CD_ORG");
    ensure!(
        policy::receipt_identity(
            receipt["repository"] == repository,
            receipt["run"] == get("SOURCE_RUN"),
            receipt["attempt"] == get("SOURCE_ATTEMPT"),
            receipt["sha"] == get("SOURCE_SHA"),
            receipt["tree"] == get("SOURCE_TREE"),
            !prod.is_empty(),
            !staging.is_empty(),
            !prod.eq_ignore_ascii_case(staging)
        ),
        "Staging receipt or target identity differs from the selected run"
    );
    deployment_target(repository, get("CD_PROJECT"), get("CD_APP"), prod)?;
    let target = deployment_target(repository, get("CD_PROJECT"), get("CD_APP"), staging)?;
    manifest_digests(&target, &receipt["manifest"])
}

// verus-boundary a2f94ca9b858072756809a05ead48f33312e32b79c07683c64d82113d339e6b6 Reads a workflow file and parses its JSON bytes.
fn read_json(path: impl AsRef<Path>) -> Result<Value> {
    let path = path.as_ref();
    serde_json::from_slice(&fs::read(path).with_context(|| format!("Read {}", path.display()))?)
        .with_context(|| format!("Decode {}", path.display()))
}

// verus-boundary 7953710a4beffa156da46f39fff75686e551e7151bc9adfaec46695d934f6440 Appends outputs and Markdown results to files supplied by the Actions runner.
fn append(path: &str, content: &str) -> Result<()> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("Open {path}"))?
        .write_all(content.as_bytes())?;
    Ok(())
}

// verus-boundary 620a83e58a3eb6bfca042e27339fd3e12e15fa2ea8220fa405d4bdec354b8169 Configures the reqwest client for bounded HTTP reads with redirects disabled.
fn http_client(timeout: u64) -> Result<Client> {
    Ok(Client::builder()
        .user_agent("lean4human-infra")
        .redirect(Policy::none())
        .timeout(Duration::from_secs(timeout))
        .build()?)
}

// verus-boundary b3b2fa5a1c215bab4c3dbdc8bec2cffebd558908b2b085306869c0a2d207e7e1 Resolves PR and commit identities from GitHub and Git, then serializes the selected run identifiers for downstream Actions steps.
pub fn select(
    env: &Environment,
    pull_event: Option<&Value>,
    mut github: impl FnMut(&str) -> Result<Value>,
    exec: &mut Execute<'_>,
) -> Result<String> {
    let repository = var(env, "GITHUB_REPOSITORY");
    let sha = var(env, "GITHUB_SHA");
    ensure!(policy::git_oid(sha.as_bytes()), "Invalid GitHub SHA");
    let tree = rev_parse(&format!("{sha}^{{tree}}"), exec)?;
    let base = rev_parse(&format!("{sha}^1"), exec)?;
    let merged;
    let pr = if let Some(pr) = pull_event {
        let head = rev_parse(&format!("{sha}^2"), exec)?;
        ensure!(
            policy::pr_merge_parents(policy::git_oid(base.as_bytes()), pr["head"]["sha"] == head),
            "Invalid PR merge base or second parent differs from event head"
        );
        pr
    } else {
        merged = github(&format!("commits/{sha}/pulls?per_page=100"))?;
        merged_main_pull(repository, sha, &merged)?
    };
    let mode = main_release(repository, pr)?;
    let head = field(&pr["head"], "sha")?;
    if mode == ReleaseMode::Single {
        let dev = rev_parse("refs/remotes/origin/dev^{commit}", exec)?;
        require_hotfix(sha, &dev, &base, exec)?;
    }
    let (artifact, run) = find_staged_release(repository, github, |source| {
        staging_matches(mode, head, &base, sha, &tree, source, exec)
    })?;
    let source = field(&run, "head_sha")?;
    let source_tree = rev_parse(&format!("{source}^{{tree}}"), exec)?;
    let mode = match mode {
        ReleaseMode::Batch => "batch",
        ReleaseMode::Single => "single",
    };
    let id = |v: &Value| {
        v.as_u64()
            .context("Invalid GitHub artifact or run identifier")
    };
    Ok(format!("mode={mode}\nbase={base}\nartifact={}\nrun={}\nattempt={}\nsha={source}\ntree={source_tree}\n",id(&artifact["id"])?,id(&run["id"])?,id(&run["run_attempt"])?))
}

// verus-boundary ac29fe9167b1c1f6657cd5243135a075381ce3167d2ff85db3c1f6a6565fac34 Dispatches the promotion CLI, supplies process environment, files and HTTP transport, and writes workflow outputs and summaries.
pub fn run(args: &[String]) -> Result<()> {
    let env: Environment = std::env::vars().collect();
    let get = |key| var(&env, key);
    let command = match args {
        [name] => name.as_str(),
        _ => bail!("Expected one promotion command"),
    };
    let repository = get("GITHUB_REPOSITORY");
    let sha = get("GITHUB_SHA");
    let dir = Path::new(get("RUNNER_TEMP")).join("chrono-cd");
    let summary = get("GITHUB_STEP_SUMMARY");
    let output = get("GITHUB_OUTPUT");
    let receipt = dir.join("staging.json");
    match command {
        "destination" => println!("{}", release_destination(&env)?),
        "verify-hotfix" => {
            let dev = rev_parse("refs/remotes/origin/dev^{commit}", &mut execute)?;
            require_hotfix(sha, &dev, get("MAIN_BASE"), &mut execute)?;
            append(
                summary,
                &format!("\nVerified main hotfix `{sha}` is included in dev `{dev}`.\n"),
            )?;
        }
        "record" => {
            let client = http_client(20)?;
            let origin = get("STAGING_ORIGIN");
            smoke_staging(origin, &read_json("app.config.json")?, |url| {
                let response = client.get(url).send()?;
                ensure!(
                    response.status().is_success(),
                    "Staging {url} returned HTTP {}",
                    response.status()
                );
                Ok(response.text()?)
            })?;
            let manifest = read_json(dir.join("app.json"))?;
            let target =
                deployment_target(repository, get("CD_PROJECT"), get("CD_APP"), get("CD_ORG"))?;
            let digests = manifest_digests(&target, &manifest)?;
            let generation = get("STAGING_GENERATION");
            let data = json!({"repository":repository,"sha":sha,"tree":rev_parse(&format!("{sha}^{{tree}}"),&mut execute)?,"run":get("GITHUB_RUN_ID"),"attempt":get("GITHUB_RUN_ATTEMPT"),"origin":origin,"generation":generation,"manifest":manifest});
            fs::write(receipt, format!("{data}\n"))?;
            append(summary,&format!("\nStaging smoke checks passed at {origin}, generation {generation}.\n\n- Web `{}`\n- API `{}`\n",field(&digests,"web")?,field(&digests,"api")?))?;
        }
        "select" => {
            let client = http_client(30)?;
            let api = |path: &str| -> Result<Value> {
                let url = format!("{}/repos/{repository}/{path}", get("GITHUB_API_URL"));
                let response = client
                    .get(url)
                    .bearer_auth(get("GH_TOKEN"))
                    .header("Accept", "application/vnd.github+json")
                    .send()?;
                ensure!(
                    response.status().is_success(),
                    "GitHub Actions {path} HTTP {}",
                    response.status()
                );
                Ok(response.json()?)
            };
            let event = if get("GITHUB_EVENT_NAME") == "pull_request" {
                Some(read_json(get("GITHUB_EVENT_PATH"))?)
            } else {
                None
            };
            append(
                output,
                &select(
                    &env,
                    event.as_ref().map(|e| &e["pull_request"]),
                    api,
                    &mut execute,
                )?,
            )?;
        }
        "verify-receipt" => {
            let digests = verified_digests(&env, &read_json(receipt)?)?;
            append(
                output,
                &format!(
                    "web={}\napi={}\n",
                    field(&digests, "web")?,
                    field(&digests, "api")?
                ),
            )?;
            append(summary,&format!("\nVerified [staging run]({}/{repository}/actions/runs/{}/attempts/{}), commit `{}`.\n",get("GITHUB_SERVER_URL"),get("SOURCE_RUN"),get("SOURCE_ATTEMPT"),get("SOURCE_SHA")))?;
        }
        _ => bail!("Expected destination, verify-hotfix, record, select or verify-receipt"),
    }
    Ok(())
}
