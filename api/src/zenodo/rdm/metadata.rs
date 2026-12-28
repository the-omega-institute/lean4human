use super::*;

const TEAM: &str = "The Omega Institute";
const AFFILIATION: &str = "A project of ChronoAI Pte. Ltd., Singapore";
// verus-boundary caab21905cd28ea2935ff9656257a7411c696f1792d302e78a21576917375081 Encode the approved plain text as HTML text for the RDM description field.
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
// verus-boundary 5368313d6b435e36147ef8734ed0c053742e2da0fb7b34fdb771d4b7e11370f1 Apply eligible to the frozen work and translate approved authors, affiliations, date and subjects to RDM JSON.
pub(crate) fn draft(w: &Value, key: &str) -> Result<Value> {
    render(w, key, w["authorship"]["authors_approved"] == true)
}

// The submitted byline may be checked before the separate rights decision. A preview never reaches the transport.
// verus-boundary 65f81906ad508028ab6c0f5d90608a52febb57ac6a46e2cba0e2c2b30ddd5ab9 Render the proposed metadata for schema checks without issuing any RDM operation.
pub(crate) fn preview(w: &Value, key: &str) -> Result<Value> {
    render(w, key, true)
}

// verus-boundary 45a1984944c923dc1fbeb99ed400b5610e0af3af5ffaabc64512651dc7bcdf01 Project creator and license fields to the RDM wire format using zenodo_eligible.
fn render(w: &Value, key: &str, authorized: bool) -> Result<Value> {
    let a = &w["authorship"];
    ensure(
        policy::zenodo_eligible(
            w["license"] == "CC-BY-4.0",
            w.get("doi") == Some(&Value::Null),
            a["track"] == "joint",
            authorized,
            match (a.get("joint_policy"), a.get("company_approval")) {
                (Some(rule), None) => rule == crate::zenodo::JOINT_POLICY,
                (None, Some(id)) => hex(text(id), 40),
                _ => false,
            },
            a.get("archive_doi").is_none(),
        ),
        "joint approval and uncited edition required",
    )?;
    let authors = w["authors"]
        .as_array()
        .ok_or(Error::Invalid("missing authors"))?;
    let creators = w["creators"]
        .as_array()
        .ok_or(Error::Invalid("missing RDM creators"))?;
    ensure(
        (2..=100).contains(&authors.len()) && creators.len() == authors.len(),
        "creator count differs",
    )?;
    let mut approved = Vec::new();
    for (i, (author, creator)) in authors.iter().zip(creators).enumerate() {
        let p = &creator["person_or_org"];
        let name = text(&author["name"]);
        let mut person = if i == authors.len() - 1 {
            ensure(
                name == TEAM
                    && author["affiliation"] == AFFILIATION
                    && p["type"] == "organizational"
                    && p["name"] == TEAM
                    && author.get("orcid").is_none(),
                "organizational author required",
            )?;
            json!({"type":"organizational","name":TEAM})
        } else {
            let family = text(&p["family_name"]);
            let given = text(&p["given_name"]);
            let canonical = format!("{family}, {given}");
            ensure(
                p["type"] == "personal"
                    && !family.trim().is_empty()
                    && !given.trim().is_empty()
                    && name != TEAM
                    && (name == format!("{given} {family}") || name == canonical)
                    && p.get("name").is_none_or(|n| *n == canonical || *n == name),
                "personal creator differs",
            )?;
            json!({"type":"personal","family_name":family,"given_name":given})
        };
        if let Some(orcid) = author.get("orcid") {
            ensure(!text(orcid).is_empty(), "blank ORCID")?;
            person["identifiers"] = json!([{"scheme":"orcid","identifier":orcid}]);
        }
        ensure(
            p.get("identifiers") == person.get("identifiers"),
            "creator identifiers differ",
        )?;
        let mut item = json!({"person_or_org":person});
        if let Some(affiliation) = author.get("affiliation") {
            ensure(!text(affiliation).trim().is_empty(), "blank affiliation")?;
            item["affiliations"] = json!([{"name":affiliation}]);
        }
        ensure(
            item.get("affiliations") == creator.get("affiliations"),
            "affiliation differs",
        )?;
        approved.push(item);
    }
    let date = time::OffsetDateTime::parse(
        text(&w["published_on"]),
        &time::format_description::well_known::Rfc3339,
    )
    .map_err(|_| Error::Invalid("invalid publication date"))?;
    let title = text(&w["title"]);
    let abstract_text = text(&w["abstract_text"]);
    ensure(
        !title.trim().is_empty() && !abstract_text.trim().is_empty(),
        "missing publication text",
    )?;
    Ok(
        json!({"access":{"record":"public","files":"public"},"files":{"enabled":true},"metadata":{
            "publisher":"Zenodo","title":title,"description":format!("<p>{}</p>",escape(abstract_text)),"publication_date":date.date().to_string(),
            "resource_type":{"id":"publication-preprint"},"rights":[{"id":"cc-by-4.0"}],"creators":approved,
            "version":w["current_version"].to_string(),"subjects":[{"subject":w["work"]},{"subject":key}]
        }}),
    )
}

// verus-boundary 822a599c87ed4001c9260967a4de77232e4c17fc9ec4c3efd612a703c696f8a7 Normalize RDM's personal display names and compare registry metadata, access, version and optional PID against the draft.
pub(crate) fn verify(
    r: &Value,
    expected: &Value,
    work: &Value,
    id: u64,
    published: bool,
) -> Result<()> {
    let m = &r["metadata"];
    let e = &expected["metadata"];
    // A draft may have an automatically assigned Zenodo PID. Do not
    // publish an external DOI or accept an unrelated pre-reservation.
    if let Some(pid) = r["pids"].get("doi") {
        ensure(
            pid["provider"] != "external"
                && record(text(&pid["identifier"])).is_some_and(|(_, n)| n == id),
            "unexpected DOI binding",
        )?;
    }
    ensure(
        number(r)? == id
            && r["is_published"] == published
            && r["versions"]["index"] == work["current_version"]
            && work
                .get("parent_record")
                .is_none_or(|p| *p == r["parent"]["id"])
            && work.get("previous_record").is_none_or(|p| *p != r["id"])
            && r["files"]["enabled"] == true
            && r["access"]["record"] == "public"
            && r["access"]["files"] == "public"
            && r["access"]["embargo"]["active"] != true
            && m["resource_type"]["id"] == e["resource_type"]["id"]
            && m["rights"]
                .as_array()
                .is_some_and(|a| a.len() == 1 && a[0]["id"] == "cc-by-4.0")
            && [
                "publisher",
                "title",
                "version",
                "publication_date",
                "description",
                "subjects",
            ]
            .iter()
            .all(|k| m[*k] == e[*k]),
        "registry edition differs",
    )?;
    let actual = m["creators"]
        .as_array()
        .ok_or(Error::Invalid("missing registry creators"))?;
    let approved = e["creators"]
        .as_array()
        .ok_or(Error::Invalid("missing approved creators"))?;
    ensure(
        actual.len() == approved.len(),
        "registry author count differs",
    )?;
    for (creator, want) in actual.iter().zip(approved) {
        let mut c = creator.clone();
        let p = c
            .get_mut("person_or_org")
            .and_then(Value::as_object_mut)
            .ok_or(Error::Invalid("invalid RDM creator"))?;
        if p.get("type") == Some(&json!("personal")) && p.contains_key("name") {
            ensure(
                p["name"]
                    == format!(
                        "{}, {}",
                        text(&want["person_or_org"]["family_name"]),
                        text(&want["person_or_org"]["given_name"])
                    ),
                "registry personal name differs",
            )?;
            p.remove("name");
        }
        ensure(c == *want, "registry authorship differs")?;
    }
    Ok(())
}
