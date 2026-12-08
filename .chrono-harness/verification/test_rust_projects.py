import unittest

from rust_projects import missing_proofs


class RustProjectsTest(unittest.TestCase):
    def setUp(self):
        self.project = {
            "id": "api", "kind": "production", "language": "rust", "test_project": "api-tests",
            "actions": {"verify": {"operation": "prove.api", "tool": "verus"}},
        }
        self.file = {
            "owner": "api", "surface": "product", "path": "api/src/page.rs",
            "edges": [{"kind": "test-execution", "to": "test:api-tests"}],
            "verification": {"role": "program", "roots": [{"operation": "prove.api", "path": "api/src/page.rs"}]},
        }
        self.projects = {"projects": [self.project], "scripts": []}
        self.files = {"files": [self.file], "execution_plans": {"test:api-tests": {"operations": ["prove.api"]}}}

    def missing(self):
        return list(missing_proofs(self.projects, self.files))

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
        action = {"operation": "prove.access", "tool": "verus"}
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
        self.assertEqual(self.missing(), [])
        self.project.update(kind="production", language="typescript")
        self.assertEqual(self.missing(), [])

    def test_script_uses_its_registered_test(self):
        self.projects["projects"] = []
        self.projects["scripts"] = [dict(self.project, path=self.file["path"], test_script="api-tests")]
        self.assertEqual(self.missing(), [])
        script = self.projects["scripts"][0]
        del script["test_script"]
        self.assert_missing("register the test plan")
        script["tests_for"] = "another-script"
        self.assertEqual(self.missing(), [])
        del script["tests_for"]
        script["test_script"] = "api-tests"
        self.file["verification"]["role"] = "data"
        self.assert_missing("api: register a production Verus root")


if __name__ == "__main__":
    unittest.main()
