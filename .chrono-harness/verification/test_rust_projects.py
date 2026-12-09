import json
import unittest
from pathlib import Path
from subprocess import CompletedProcess
from unittest.mock import patch

from rust_projects import POLICY_TEST, missing_proofs, production_sources, registered_view
from rust_source import inspect_source


class RustProjectsTest(unittest.TestCase):
    def setUp(self):
        self.project = {
            "id": "api", "kind": "production", "language": "rust", "test_project": "api-tests",
            "actions": {"verify": {"operation": "prove.api", "tool": "verus",
                                   "argv": ["--no-cheating", "--no-external-by-default", "api/src/page.rs"]}},
        }
        self.file = {
            "owner": "api", "surface": "product", "path": "api/src/page.rs",
            "edges": [{"kind": "test-execution", "to": "test:api-tests"},
                      {"kind": "test-execution", "to": POLICY_TEST}],
            "verification": {"role": "program", "roots": [{"operation": "prove.api", "path": "api/src/page.rs"}]},
        }
        self.projects = {"projects": [self.project], "scripts": []}
        self.files = {"files": [self.file], "execution_plans": {"test:api-tests": {"operations": ["prove.api"]}}}

        self.sources = {}

    def missing(self):
        return list(missing_proofs(self.projects, self.files,
                                   lambda path: self.sources.get(path, b"")))

    def assert_missing(self, text):
        self.assertIn(text, "\n".join(self.missing()))

    def test_product_source_selects_its_own_proof(self):
        self.assertEqual(self.missing(), [])
        self.file["owner"] = "shared"
        self.file["edges"].append({"kind": "runtime-input", "to": "project:api"})
        self.assertEqual(self.missing(), [])

    def test_foreign_source_or_another_projects_proof_is_insufficient(self):
        self.file["owner"] = "template"
        self.assert_missing("api: register a production Verus root")
        self.file["owner"] = "api"
        self.projects["projects"].append(dict(self.project, id="other"))
        self.assert_missing("other: register a production Verus root")

    def test_missing_unscheduled_and_unreachable_proof(self):
        self.files["execution_plans"]["test:api-tests"]["operations"].clear()
        self.assert_missing("schedule prove.api in test:api-tests")
        self.files["execution_plans"]["test:api-tests"]["operations"].append("prove.api")
        self.file["edges"].clear()
        self.assert_missing("missing test-execution edge to test:api-tests")
        self.files["files"].clear()
        self.assert_missing("bind prove.api to a production source")

    def test_every_production_root_requires_its_scheduled_verus_action(self):
        action = {"operation": "prove.access", "tool": "verus",
                  "argv": ["--no-cheating", "--no-external-by-default", "api/src/access.rs"]}
        root = {"operation": "prove.access", "path": "api/src/access.rs"}
        source = dict(self.file, path=root["path"], verification={"role": "program", "roots": [root]})
        self.files["files"].append(source)
        self.project["actions"]["verify_access"] = action
        plan = self.files["execution_plans"]["test:api-tests"]["operations"]
        plan.append("prove.access")
        self.assertEqual(self.missing(), [])

        plan.remove("prove.access")
        self.assert_missing("schedule prove.access in test:api-tests")
        plan.append("prove.access")
        action["tool"] = "rustup"
        self.assert_missing("prove.access requires a Verus action")
        action["tool"] = "verus"
        source["edges"] = []
        self.assert_missing("api (api/src/access.rs): missing test-execution edge")
        self.files["files"].remove(source)
        self.assert_missing("bind prove.access to a production source")

    def test_all_roots_of_the_same_file_are_required(self):
        self.file["verification"]["roots"].append({"operation": "prove.extra", "path": "api/src/lib.rs"})
        self.assert_missing("prove.extra requires a Verus action")

    def test_rust_tests_and_non_rust_projects(self):
        self.project["kind"] = "test"
        self.project["actions"].clear()
        self.file["surface"] = "test"
        self.assertEqual(self.missing(), [])
        self.project.update(kind="production", language="typescript")
        self.file.update(surface="product", path="web/index.ts")
        self.assertEqual(self.missing(), [])

    def test_script_uses_its_registered_test(self):
        self.projects["projects"] = []
        self.projects["scripts"] = [dict(self.project, path=self.file["path"], test_script="api-tests")]
        self.assertEqual(self.missing(), [])
        script = self.projects["scripts"][0]
        del script["test_script"]
        self.assert_missing("register the test plan")
        script["tests_for"] = "another-script"
        self.file["surface"] = "test"
        self.assertEqual(self.missing(), [])
        del script["tests_for"]
        self.file["surface"] = "product"
        script["test_script"] = "api-tests"
        self.file["verification"]["role"] = "data"
        self.assert_missing("api: register a production Verus root")


    def test_new_unregistered_function_and_unreachable_contract(self):
        path = "api/src/limit.rs"
        source = dict(self.file, path=path)
        del source["verification"]
        self.files["files"].append(source)
        self.sources[path] = b"fn allows(n: usize) -> bool { n < 8 }"
        self.assert_missing("allows: missing a production Verus ensures contract")
        self.sources[path] = b"#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (n < 8)))] " + self.sources[path]
        self.assert_missing("allows: register the production source")
        source["verification"] = self.file["verification"]
        self.assertEqual(self.missing(), [])  # nested module of the same proof crate
        source["edges"] = source["edges"][:1]
        self.assert_missing(f"missing test-execution edge to {POLICY_TEST}")

    def test_mixed_language_unit_with_rust_runtime_keeps_its_obligations(self):
        self.project["language"] = "javascript"
        self.file["edges"].append({"kind": "runtime-input", "to": "project:api"})
        self.assertEqual([f["path"] for f in production_sources(self.projects, self.files)],
                         [self.file["path"]])
        self.project["actions"].clear()
        self.file.pop("verification")
        self.assert_missing("register a production Verus root")

    def test_strict_mode_and_matching_compilation_root(self):
        argv = self.project["actions"]["verify"]["argv"]
        argv.remove("--no-cheating")
        self.assert_missing("must use both strict Verus flags")
        argv[-1] = "api/src/other.rs"
        self.assert_missing("must compile its declared root api/src/page.rs")

    def test_unowned_production_source_cannot_hide_behind_test_edges(self):
        path = "api/src/unregistered.rs"
        file = dict(self.file, path=path, owner="host", edges=[])
        self.files["files"].append(file)
        for edges in ([], [{"kind": "test-execution", "to": "test:api-tests"}]):
            with self.subTest(edges=edges):
                file["edges"] = edges
                self.assert_missing(f"{path}: register the production owner or runtime-input")
        file["surface"] = "test"
        self.assertEqual(self.missing(), [])

    def test_verification_must_cover_the_whole_crate(self):
        argv = self.project["actions"]["verify"]["argv"]
        for option in ("--verify-root", "--verify-module=inner", "--verify-only-module",
                       "--verify-function=sibling", "--no-verify", "--no-lifetime", "--no-erasure-check"):
            with self.subTest(option=option):
                argv.append(option)
                self.assert_missing(f"prove.api: {option} restricts production verification")
                argv.pop()

    def test_registered_root_rejects_a_removed_contract(self):
        path = self.file["path"]
        body = b"fn allows(n: usize) -> bool { n < 8 }"
        self.sources[path] = b"#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (n < 8)))] " + body
        self.assertEqual(self.missing(), [])
        self.sources[path] = body
        self.assert_missing("allows: missing a production Verus ensures contract")

    def test_registered_source_reads_current_inline_boundary(self):
        path = self.file["path"]
        body = b"async fn send() { socket().await; }"
        [function] = inspect_source(path, body)
        marker = f"// verus-boundary {function.fingerprint} Awaits the network socket.\n".encode()
        self.sources[path] = marker + body
        self.assertEqual(self.missing(), [])
        self.sources[path] = marker + b"async fn send() { if allowed() { socket().await; } }"
        self.assert_missing("boundary fingerprint no longer matches")
        self.sources[path] = body
        self.assert_missing("send: missing a production Verus ensures contract")

    @patch("rust_projects.subprocess.run")
    @patch("rust_projects.read")
    @patch("rust_projects.Path.glob")
    def test_registration_tool_projects_root_and_fragment_inputs(self, glob, read, run):
        config = {"registries": {"projects": "registry/projects.json", "filemap": "registry/FILEMAP.json"},
                  "tools": [{"id": "chrono-judge-registration", "program": "registration/bin"}]}
        fragment = Path("registry/filemap.application.json")
        glob.return_value = [fragment]
        read.side_effect = lambda path: {"path": str(path)}
        run.return_value = CompletedProcess([], 0, '{"filemap":{},"projects":{}}', "")
        self.assertEqual(registered_view(config), {"filemap": {}, "projects": {}})
        args, kwargs = run.call_args
        self.assertEqual(args[0], ["registration/bin", "filemap-view-v1"])
        request = json.loads(kwargs["input"])
        self.assertEqual(request["documents"][str(fragment)], {"path": str(fragment)})
        run.return_value = CompletedProcess([], 2, "", "duplicate registration")
        with self.assertRaisesRegex(ValueError, "exited 2: duplicate registration"):
            registered_view(config)


if __name__ == "__main__":
    unittest.main()
