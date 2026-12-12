use vstd::prelude::*;

verus! {

#[derive(Debug)]
enum LocaleSource { Url, Saved, Fallback }

fn locale_source(explicit: bool, saved: bool) -> (result: LocaleSource)
    ensures
        (result is Url) == (explicit),
        (result is Saved) == (!explicit && saved),
        (result is Fallback) == (!explicit && !saved),
{
    use LocaleSource::*;
    if explicit { Url } else if saved { Saved } else { Fallback }
}

fn restore_bookmark(eligible: bool, known: bool, canonical: bool) -> (result: bool)
    ensures
        result == (eligible && known && canonical),
{
    eligible && known && canonical
}

fn permission_bookmark(admin: bool, guide: bool) -> (result: bool)
    ensures
        result == (admin && guide),
{
    admin && guide
}

#[derive(Debug)]
enum ServiceSetup { None, Catalog, Connection }

fn service_setup(service: bool, subject: bool, catalog: bool) -> (result: ServiceSetup)
    ensures
        (result is None) == (!service || !subject),
        (result is Catalog) == (service && subject && catalog),
        (result is Connection) == (service && subject && !catalog),
{
    use ServiceSetup::*;
    if service && subject { if catalog { Catalog } else { Connection } } else { None }
}

fn personal_owner(subject: bool, host: bool, personal: bool, matches: bool) -> (result: bool)
    ensures
        result == (subject && host && personal && matches),
{
    host && personal && matches && subject
}

#[derive(Debug)]
enum AccountView { Redacted, Personal, Denied }

fn account_view(owner: bool, current: bool, browser: bool) -> (result: AccountView)
    ensures
        (result is Redacted) == (!owner),
        (result is Personal) == (owner && current && browser),
        (result is Denied) == (owner && (!current || !browser)),
{
    use AccountView::*;
    if !owner { Redacted } else if current && browser { Personal } else { Denied }
}

#[derive(Debug)]
enum PermissionView { Error, Waiting, Editor, Signin }

fn permission_view(error: bool, session: bool, leaving: bool, subject: bool) -> (result: PermissionView)
    ensures
        (result is Error) == (error),
        (result is Waiting) == (!error && (!session || leaving)),
        (result is Editor) == (!error && session && !leaving && subject),
        (result is Signin) == (!error && session && !leaving && !subject),
{
    use PermissionView::*;
    if error { Error } else if !session || leaving { Waiting } else if subject { Editor } else { Signin }
}

fn save_permission(valid: bool, changed: bool, saving: bool) -> (result: bool)
    ensures
        result == (valid && changed && !saving),
{
    !saving && changed && valid
}

#[derive(Debug)]
enum ClaimHeading { Hidden, Resolution, Kind }

fn claim_heading(claim: bool, resolved: bool, open: bool) -> (result: ClaimHeading)
    ensures
        (result is Hidden) == (!claim || !resolved),
        (result is Resolution) == (claim && resolved && open),
        (result is Kind) == (claim && resolved && !open),
{
    use ClaimHeading::*;
    if !claim || !resolved { Hidden } else if open { Resolution } else { Kind }
}

fn show_claim_evidence(resolved: bool, claim: bool, reference: bool) -> (result: bool)
    ensures
        result == (resolved && claim && reference),
{
    reference && resolved && claim
}

#[derive(Debug)]
enum ProblemAction { Contribute, Disproofs, Proofs }

fn problem_action(resolved: bool, disproof: bool) -> (result: ProblemAction)
    ensures
        (result is Contribute) == (!resolved),
        (result is Disproofs) == (resolved && disproof),
        (result is Proofs) == (resolved && !disproof),
{
    use ProblemAction::*;
    if !resolved { Contribute } else if disproof { Disproofs } else { Proofs }
}

#[derive(Debug)]
enum InscriptionDisplay { Hidden, Commit, Named }

fn inscription_display(settled: bool, has_inscription: bool, has_author: bool) -> (result: InscriptionDisplay)
    ensures
        (result is Hidden) == (!settled || !has_inscription),
        (result is Commit) == (settled && has_inscription && !has_author),
        (result is Named) == (settled && has_inscription && has_author),
{
    use InscriptionDisplay::*;
    if !settled || !has_inscription { Hidden } else if has_author { Named } else { Commit }
}

#[derive(Debug)]
enum TagAnnotation { Date, Unknown, Plain }

fn tag_annotation(background: bool, dated: bool, original: bool, sole: bool) -> (result: TagAnnotation)
    ensures
        (result is Date) == (background && dated),
        (result is Unknown) == (background && !dated && original && sole),
        (result is Plain) == (!background || (!dated && (!original || !sole))),
{
    use TagAnnotation::*;
    if background && dated { Date } else if background && original && sole { Unknown } else { Plain }
}

fn valid_appearance(name: bool, layout: bool, theme: bool, assistant: bool, service: bool) -> (result: bool)
    ensures result == (name && layout && theme && assistant && service),
{
    name && layout && theme && assistant && service
}

fn valid_service(provided: bool, id: bool, slug: bool) -> (result: bool)
    ensures result == (!provided || (id && slug)),
{
    !provided || (id && slug)
}

fn formula_matches(problem: bool, target: bool, baseline: bool, digest: bool) -> (result: bool)
    ensures result == (problem && target && baseline && digest),
{
    problem && target && baseline && digest
}

#[derive(Debug)]
enum ContributorView { Invalid, Loading, Error, Missing, Profile }

fn contributor_view(valid_id: bool, loading: bool, error: bool, not_found: bool) -> (result: ContributorView)
    ensures
        (result is Invalid) == (!valid_id),
        (result is Loading) == (valid_id && loading),
        (result is Error) == (valid_id && !loading && error),
        (result is Missing) == (valid_id && !loading && !error && not_found),
        (result is Profile) == (valid_id && !loading && !error && !not_found),
{
    use ContributorView::*;
    if !valid_id { Invalid } else if loading { Loading } else if error { Error }
    else if not_found { Missing } else { Profile }
}

fn contributor_link_allowed(valid_id: bool, first_accepted: bool) -> (result: bool)
    ensures result == (valid_id && first_accepted),
{
    valid_id && first_accepted
}

// A knowledge-graph card shares only a public work with at least one charted edge
// or public node, and never a private review record.
fn work_share_allowed(public_work: bool, has_charted_content: bool, includes_private_review: bool) -> (result: bool)
    ensures result == (public_work && has_charted_content && !includes_private_review),
{
    public_work && has_charted_content && !includes_private_review
}

#[derive(Debug)]
enum SolutionRole { Unsettled, First, Followup }

// A verified solution is the first inscription only when its SHA equals the accepted one.
fn solution_history_role(has_accepted_sha: bool, matches_accepted_sha: bool) -> (result: SolutionRole)
    ensures
        (result is Unsettled) == (!has_accepted_sha),
        (result is First) == (has_accepted_sha && matches_accepted_sha),
        (result is Followup) == (has_accepted_sha && !matches_accepted_sha),
{
    use SolutionRole::*;
    if !has_accepted_sha { Unsettled } else if matches_accepted_sha { First } else { Followup }
}

}

#[verifier::external]
fn bit(mask: usize, position: u32) -> bool {
    mask & (1 << position) != 0
}

// The verification driver checks the identity and completeness of these finite domains.
#[verifier::external]
fn main() {
    for mask in 0..(1 << 2) {
        let result = locale_source(bit(mask, 0), bit(mask, 1));
        println!("localeSource {mask} {result:?}");
    }
    for mask in 0..(1 << 3) {
        let result = restore_bookmark(bit(mask, 0), bit(mask, 1), bit(mask, 2));
        println!("restoreBookmark {mask} {result:?}");
    }
    for mask in 0..(1 << 2) {
        let result = permission_bookmark(bit(mask, 0), bit(mask, 1));
        println!("permissionBookmark {mask} {result:?}");
    }
    for mask in 0..(1 << 3) {
        let result = service_setup(bit(mask, 0), bit(mask, 1), bit(mask, 2));
        println!("serviceSetup {mask} {result:?}");
    }
    for mask in 0..(1 << 4) {
        let result = personal_owner(bit(mask, 0), bit(mask, 1), bit(mask, 2), bit(mask, 3));
        println!("personalOwner {mask} {result:?}");
    }
    for mask in 0..(1 << 3) {
        let result = account_view(bit(mask, 0), bit(mask, 1), bit(mask, 2));
        println!("accountView {mask} {result:?}");
    }
    for mask in 0..(1 << 4) {
        let result = permission_view(bit(mask, 0), bit(mask, 1), bit(mask, 2), bit(mask, 3));
        println!("permissionView {mask} {result:?}");
    }
    for mask in 0..(1 << 3) {
        let result = save_permission(bit(mask, 0), bit(mask, 1), bit(mask, 2));
        println!("savePermission {mask} {result:?}");
    }
    for mask in 0..(1 << 3) {
        let result = claim_heading(bit(mask, 0), bit(mask, 1), bit(mask, 2));
        println!("claimHeading {mask} {result:?}");
    }
    for mask in 0..(1 << 3) {
        let result = show_claim_evidence(bit(mask, 0), bit(mask, 1), bit(mask, 2));
        println!("showClaimEvidence {mask} {result:?}");
    }
    for mask in 0..(1 << 2) {
        let result = problem_action(bit(mask, 0), bit(mask, 1));
        println!("problemAction {mask} {result:?}");
    }
    for mask in 0..(1 << 3) {
        let result = inscription_display(bit(mask, 0), bit(mask, 1), bit(mask, 2));
        println!("inscriptionDisplay {mask} {result:?}");
    }
    for mask in 0..(1 << 4) {
        let result = tag_annotation(bit(mask, 0), bit(mask, 1), bit(mask, 2), bit(mask, 3));
        println!("tagAnnotation {mask} {result:?}");
    }
    for mask in 0..(1 << 5) {
        let result = valid_appearance(bit(mask, 0), bit(mask, 1), bit(mask, 2), bit(mask, 3), bit(mask, 4));
        println!("validAppearance {mask} {result:?}");
    }
    for mask in 0..(1 << 3) {
        let result = valid_service(bit(mask, 0), bit(mask, 1), bit(mask, 2));
        println!("validService {mask} {result:?}");
    }
    for mask in 0..(1 << 4) {
        let result = formula_matches(bit(mask, 0), bit(mask, 1), bit(mask, 2), bit(mask, 3));
        println!("formulaMatches {mask} {result:?}");
    }
    for mask in 0..(1 << 4) {
        let result = contributor_view(bit(mask, 0), bit(mask, 1), bit(mask, 2), bit(mask, 3));
        println!("contributorView {mask} {result:?}");
    }
    for mask in 0..(1 << 2) {
        let result = contributor_link_allowed(bit(mask, 0), bit(mask, 1));
        println!("contributorLinkAllowed {mask} {result:?}");
    }
    for mask in 0..(1 << 3) {
        let result = work_share_allowed(bit(mask, 0), bit(mask, 1), bit(mask, 2));
        println!("workShareAllowed {mask} {result:?}");
    }
    for mask in 0..(1 << 2) {
        let result = solution_history_role(bit(mask, 0), bit(mask, 1));
        println!("solutionHistoryRole {mask} {result:?}");
    }
}
