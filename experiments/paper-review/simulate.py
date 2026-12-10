"""Enumerate honest and colluding reviewers for one findings-v1 round."""

from collections import Counter
from itertools import product


def review(flawed, malicious_roles):
    """Return the verdict and indices of credited reviewers, excluding the author."""
    supporters = []
    pending = None
    for reviewer, malicious in enumerate(malicious_roles):
        # Honest reviewers flag the real defect. Colluders flag the faithful paper.
        if flawed != malicious:
            if pending is not None:
                return "changes-requested", (pending, reviewer)
            pending = reviewer
        else:
            # This report dismisses any earlier finding and provides a valid support.
            pending = None
            supporters.append(reviewer)
            if len(supporters) == 3:
                return "verified", tuple(supporters)
    return "pending", ()


def enumerate_rounds():
    for flawed in (False, True):
        by_count = [Counter() for _ in range(7)]
        for roles in product((False, True), repeat=6):
            verdict, credited = review(flawed, roles)
            row = by_count[sum(roles)]
            row["orders"] += 1
            if verdict == "pending":
                row["pending"] += 1
            elif (verdict == "verified") == flawed:
                row["wrong"] += 1
                row["wrong_credits"] += sum(roles[i] for i in credited)
            else:
                row["correct"] += 1
        yield flawed, by_count


if __name__ == "__main__":
    print("paper,malicious,orders,correct,wrong,pending,malicious_credits_on_wrong_verdicts")
    for flawed, counts in enumerate_rounds():
        for malicious, row in enumerate(counts):
            print("flawed" if flawed else "faithful", malicious, row["orders"], row["correct"],
                  row["wrong"], row["pending"], row["wrong_credits"], sep=",")
