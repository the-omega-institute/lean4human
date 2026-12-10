import unittest
from itertools import permutations
from math import comb

from simulate import enumerate_rounds, review


class ReviewTest(unittest.TestCase):
    def test_single_reviewer_cannot_settle_an_objection(self):
        self.assertEqual(review(False, [True]), ("pending", ()))
        self.assertEqual(review(True, [False]), ("pending", ()))

    def test_colluding_misreports(self):
        self.assertEqual(review(False, [True, True]), ("changes-requested", (0, 1)))
        self.assertEqual(review(True, [True, True, True]), ("verified", (0, 1, 2)))

    def test_support_survives_an_objection_but_dismissed_finding_earns_nothing(self):
        self.assertEqual(review(False, [False, True, False, False]), ("verified", (0, 2, 3)))
        self.assertEqual(review(True, [False, True, False, False]), ("changes-requested", (2, 3)))

    def test_all_six_reviewer_orders(self):
        for flawed, rows in enumerate_rounds():
            for malicious, row in enumerate(rows):
                self.assertEqual(row["orders"], comb(6, malicious))
                self.assertEqual(row["correct"] + row["wrong"] + row["pending"], row["orders"])
                self.assertEqual(row["pending"], 0)
                self.assertEqual(row["wrong_credits"], row["wrong"] * (3 if flawed else 2))

    def test_two_colluders_can_falsely_return_a_faithful_paper_in_three_orders(self):
        orders = set(permutations([True, True, False, False, False, False]))
        bad = {roles for roles in orders if review(False, roles)[0] == "changes-requested"}
        # The two must be adjacent before the third support arrives.
        self.assertEqual(bad, {tuple(i in (k, k + 1) for i in range(6)) for k in range(3)})


if __name__ == "__main__":
    unittest.main()
