"""One-time, route-less staging data migration. Input is mounted by the staging app owner."""
import base64
import gzip
import hashlib
import json
import os
import signal
from pathlib import Path

from bson import ObjectId, json_util
from pymongo import MongoClient
from pymongo.errors import DuplicateKeyError
from pymongo.write_concern import WriteConcern

DESTINATION = "cd_0f0d514881_lean4human"
SOURCE_ORG = "879a1208-0adb-4027-96fc-80fcd7f34681"

def insert_or_match(collection, document):
    try:
        collection.insert_one(document)
    except DuplicateKeyError:
        existing = collection.find_one({"_id": document["_id"]})
        if existing != document:
            raise RuntimeError("destination conflict in " + collection.name)


def restore():
    if os.environ["MONGODB_DATABASE"] != DESTINATION:
        raise ValueError("incorrect destination database")
    parts = sorted(Path("/etc/catalog-backup").glob("part-*"))
    if not parts:
        print("Awaiting mounted batch", flush=True)
        return
    compressed = base64.b64decode("".join(p.read_text() for p in parts), validate=True)
    digest = hashlib.sha256(compressed).hexdigest()
    if digest not in json.loads(os.environ["APPROVED_BATCHES"]):
        raise ValueError("batch digest differs from approved manifest")
    batch = json_util.loads(gzip.decompress(compressed))
    if batch["organizationId"] != SOURCE_ORG or batch["format"] != "lean4human-public-catalog/v1":
        raise ValueError("unexpected archive")
    with MongoClient(os.environ["MONGODB_URI"], serverSelectionTimeoutMS=15000) as client:
        db = client.get_database(DESTINATION, write_concern=WriteConcern(w="majority", j=True))
        receipt_count = 0
        for item in batch["records"]:
            topic = item["problem"]
            identifier = topic["problemId"]
            if (not isinstance(topic["_id"], ObjectId) or topic["stage"] != "ready"
                    or topic["repository"]["url"].lower() != "https://github.com/lean4human/"+identifier.lower()):
                raise ValueError("unexpected source topic")
            origin = {"organizationId":SOURCE_ORG,"problemId":identifier,
                      "repositoryId":topic["repository"]["id"]}
            review = topic.pop("sourceReview",None)
            if review is not None:
                origin["sourceReview"] = review
            topic["catalogBackupOrigin"] = origin
            mirror = item.get("mirror")
            if mirror is not None:
                if mirror["parentId"] != int(topic["repository"]["id"]) or mirror["baselineSha"] != topic["target"]["baselineSha"]:
                    raise ValueError("mirror no longer matches the source")
                url="https://github.com/lean4human-staging/"+identifier
                topic.setdefault("references",[]).append({"citation":"Staging repository (test copy)", "url":url,
                    "translations":{"zh":{"citation":"Staging 同名题仓（测试副本）"}}})
            for receipt in item["proofRecords"]:
                if (receipt.get("problemId",identifier) != identifier or
                        receipt["repositoryId"] != topic["repository"]["id"] or
                        receipt["installationId"] != topic["repository"]["installationId"] or
                        receipt["baselineSha"] != topic["target"]["baselineSha"] or
                        receipt["targetId"] != topic["target"]["id"] or
                        receipt["targetDigest"] != topic["target"]["digest"]):
                    raise ValueError("receipt belongs to a different target")
                insert_or_match(db.proofRecords, receipt)
                receipt_count += 1
            insert_or_match(db.proofProblems, topic)
        print(json.dumps({"batch":digest,"problems":len(batch["records"]),"proofRecords":receipt_count}),flush=True)


if __name__ == "__main__":
    restore()
    signal.pause()
