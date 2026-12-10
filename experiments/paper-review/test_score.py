import hashlib
import unittest

from score import evaluate, read_json


PROMPT = b"frozen paper excerpt\n"
DIGEST = hashlib.sha256(PROMPT).hexdigest()


def case(index, error):
    return {
        "id": f"Q{index}",
        "answer": "C" if error else "A",
        "faithful": "A",
        "error": error,
        "reason": "The scope is restricted in the source.",
    }


def answer(index, choice):
    return {"id": f"Q{index}", "answer": choice, "evidence": f"Excerpt {index}."}


class ScoreTests(unittest.TestCase):
    def setUp(self):
        self.key = {
            "schema": 1,
            "promptSha256": DIGEST,
            "cases": [case(i, i < 4) for i in range(1, 6)],
        }
        self.answers = [answer(i, v) for i, v in enumerate(["C", "B", "A", "A", "D"], 1)]
        self.run = {"model": "fixture", "status": "ok", "answers": self.answers}
        self.results = {"promptSha256": DIGEST, "runs": [self.run]}

    def evaluate(self):
        return evaluate(PROMPT, self.key, self.results)

    def test_every_outcome(self):
        self.answers.reverse()
        run = self.evaluate()["runs"][0]
        expected = [
            "correct_error", "wrong_reason", "missed_error",
            "correct_accept", "false_alarm",
        ]
        self.assertEqual([row["outcome"] for row in run["items"]], expected)
        self.assertEqual(run["counts"], dict.fromkeys(expected, 1))
        self.assertEqual((run["errorCases"], run["faithfulCases"]), (3, 2))
        self.assertEqual(run["items"][2]["evidence"], "Excerpt 3.")

    def test_provider_failure_and_empty_batch(self):
        self.results["runs"].insert(0, {"model": "unavailable", "status": "failed", "error": "quota"})
        failed, scored = self.evaluate()["runs"]
        self.assertEqual(failed, {"model": "unavailable", "status": "failed", "error": "quota"})
        self.assertEqual(scored["status"], "ok")
        self.results["runs"] = []
        with self.assertRaises(ValueError):
            self.evaluate()

    def test_reject_incomplete_duplicate_extra_or_malformed_responses(self):
        for responses in [
            self.answers[:-1],
            self.answers + [self.answers[0]],
            self.answers + [answer(6, "D")],
            [*self.answers[:-1], answer(5, "AB")],
            [*self.answers[:-1], {**answer(5, "B"), "evidence": "  "}],
            [*self.answers[:-1], {"id": "Q5", "evidence": "Excerpt 5."}],
            [*self.answers[:-1], None],
        ]:
            with self.subTest(responses=responses):
                self.run["answers"] = responses
                row = self.evaluate()["runs"][0]
                self.assertEqual(row["status"], "invalid")
                self.assertTrue(row["error"])
                self.assertNotIn("counts", row)

    def test_reject_mismatched_prompt_for_both_artifacts(self):
        for artifact in self.key, self.results:
            with self.subTest(artifact=artifact):
                artifact["promptSha256"] = hashlib.sha256(PROMPT.rstrip()).hexdigest()
                with self.assertRaisesRegex(ValueError, "promptSha256"):
                    self.evaluate()
                artifact["promptSha256"] = DIGEST

    def test_reject_ambiguous_key(self):
        good = self.key["cases"]
        for cases in [[], good + [case(1, False)], [dict(case(1, True), error=False)],
                      [dict(case(1, True), error=1)], [dict(case(1, True), faithful="E")],
                      [dict(case(1, True), reason="")]]:
            with self.subTest(cases=cases):
                self.key["cases"] = cases
                with self.assertRaises(ValueError):
                    self.evaluate()

    def test_require_identifiable_run_and_failure(self):
        for run in [{"model": " ", "status": "ok", "answers": self.answers},
                    {"model": "x", "status": "failed", "error": None},
                    {"model": "x", "status": "pending"}]:
            with self.subTest(run=run):
                self.results["runs"] = [run]
                self.assertEqual(self.evaluate()["runs"][0]["status"], "invalid")

    def test_reject_repeated_json_field(self):
        with self.assertRaisesRegex(ValueError, "answer"):
            read_json('{"runs":[{"answer":"A","answer":"D"}]}')


if __name__ == "__main__":
    unittest.main()
