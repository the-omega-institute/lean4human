"""Replay a frozen paper-review season with Python's standard library."""

import hashlib
import json
import sys
from pathlib import Path


OUTCOMES = ("correct_error", "wrong_reason", "missed_error", "correct_accept", "false_alarm")


def read_json(raw):
    def unique_fields(pairs):
        data = {}
        for name, value in pairs:
            if name in data:
                raise ValueError(f"duplicate JSON field: {name}")
            data[name] = value
        return data

    return json.loads(raw, object_pairs_hook=unique_fields)


def text_field(row, name):
    if not isinstance(row, dict):
        raise ValueError(f"expected an object containing {name}")
    value = row.get(name)
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"missing or empty string: {name}")
    return value


def option(row, name):
    value = text_field(row, name)
    if value not in ("A", "B", "C", "D"):
        raise ValueError(f"{row.get('id')}: invalid {name} option {value!r}")
    return value


def index_rows(rows, name):
    if not isinstance(rows, list) or not rows:
        raise ValueError(f"{name} requires a nonempty list")
    indexed = {}
    for row in rows:
        identifier = text_field(row, "id")
        if identifier in indexed:
            raise ValueError(f"{name} repeats {identifier}")
        indexed[identifier] = row
    return indexed


def outcome(case, selected):
    if not case["error"]:
        return "correct_accept" if selected == case["faithful"] else "false_alarm"
    if selected == case["faithful"]:
        return "missed_error"
    return "correct_error" if selected == case["answer"] else "wrong_reason"


def score_run(cases, run):
    model = text_field(run, "model")
    status = text_field(run, "status")
    if status == "failed":
        return {"model": model, "status": status, "error": text_field(run, "error")}
    if status != "ok":
        raise ValueError(f"unknown run status: {status!r}")
    answers = index_rows(run.get("answers"), "answers")
    if answers.keys() != cases.keys():
        missing = sorted(cases.keys() - answers.keys())
        extra = sorted(answers.keys() - cases.keys())
        raise ValueError(f"case IDs differ: missing={missing}, extra={extra}")
    counts = dict.fromkeys(OUTCOMES, 0)
    items = []
    for identifier, case in cases.items():
        response = answers[identifier]
        selected = option(response, "answer")
        evidence = text_field(response, "evidence")
        category = outcome(case, selected)
        counts[category] += 1
        items.append({
            "id": identifier, "selected": selected, "expected": case["answer"],
            "outcome": category, "evidence": evidence, "reference": case["reason"],
        })
    errors = sum(case["error"] for case in cases.values())
    return {
        "model": model, "status": status, "errorCases": errors,
        "faithfulCases": len(cases) - errors, "counts": counts, "items": items,
    }


def evaluate(prompt, key, results):
    digest = hashlib.sha256(prompt).hexdigest()
    for name, data in (("key", key), ("results", results)):
        if text_field(data, "promptSha256") != digest:
            raise ValueError(f"{name}.promptSha256 does not match prompt.txt")
    if type(key.get("schema")) is not int or key["schema"] != 1:
        raise ValueError("unsupported key schema")
    cases = index_rows(key.get("cases"), "cases")
    for identifier, case in cases.items():
        has_error = option(case, "answer") != option(case, "faithful")
        if case.get("error") is not has_error:
            raise ValueError(f"{identifier}: error flag conflicts with answer and faithful")
        text_field(case, "reason")
    runs = results.get("runs")
    if not isinstance(runs, list) or not runs:
        raise ValueError("runs requires a nonempty list")
    scored = []
    for run in runs:
        try:
            scored.append(score_run(cases, run))
        except ValueError as error:
            model = run.get("model") if isinstance(run, dict) else None
            scored.append({"model": model, "status": "invalid", "error": str(error)})
    return {"promptSha256": digest, "runs": scored}


def main():
    folder = Path(__file__).resolve().parent
    try:
        prompt = (folder / "prompt.txt").read_bytes()
        key = read_json((folder / "key.json").read_bytes())
        results = read_json((folder / "results.json").read_bytes())
        report = evaluate(prompt, key, results)
    except (OSError, ValueError) as error:
        print(error, file=sys.stderr)
        return 1
    print(json.dumps(report, ensure_ascii=False, indent=2))
    return int(any(run["status"] == "invalid" for run in report["runs"]))


if __name__ == "__main__":
    sys.exit(main())
