"""Require every declared Rust production proof to run in its unit's test plan."""
import json
import sys
from pathlib import Path


def missing_proofs(projects, filemap):
    units = [(p, p.get("test_project")) for p in projects["projects"]
             if p["kind"] == "production" and p["language"] == "rust"]
    units.extend((s, s.get("test_script")) for s in projects["scripts"]
                 if s["language"] == "rust" and "tests_for" not in s)
    for unit, test in units:
        if not test:
            yield f"{unit['id']}: register the test plan that runs its Verus actions"
            continue
        target = "test:" + test
        operations = set(filemap["execution_plans"].get(target, {}).get("operations", []))
        verified = {a["operation"] for a in unit["actions"].values() if a["tool"] == "verus"}
        project_edge = {"kind": "runtime-input", "to": "project:" + unit["id"]}
        test_edge = {"kind": "test-execution", "to": target}
        bound = set()
        for file in filemap["files"]:
            if file["owner"] != unit["id"] and project_edge not in file["edges"]:
                continue
            proof = file.get("verification", {})
            if file["surface"] != "product" or proof.get("role") != "program":
                continue
            location = f"{unit['id']} ({file['path']})"
            if test_edge not in file["edges"]:
                yield f"{location}: missing test-execution edge to {target}"
            if not proof["roots"]:
                yield f"{location}: register a production Verus root"
            for root in proof["roots"]:
                operation = root["operation"]
                bound.add(operation)
                if operation not in verified:
                    yield f"{location}: {operation} requires a Verus action on {unit['id']}"
                elif operation not in operations:
                    yield f"{location}: schedule {operation} in {target}"
        if not bound:
            yield f"{unit['id']}: register a production Verus root"
        for operation in sorted(verified - bound):
            yield f"{unit['id']}: bind {operation} to a production source in FILEMAP"


def read(path):
    return json.loads(Path(path).read_text(encoding="utf-8"))


if __name__ == "__main__":
    registries = read(".chrono-harness/config.json")["registries"]
    missing = list(missing_proofs(read(registries["projects"]), read(registries["filemap"])))
    for diagnostic in missing:
        print(diagnostic, file=sys.stderr)
    sys.exit(bool(missing))
