export function localeSource(explicit: boolean, saved: boolean) {
  if (explicit) return 'url'
  return saved ? 'saved' : 'fallback'
}

export function restoreBookmark(eligible: boolean, known: boolean, canonical: boolean) {
  return eligible && known && canonical
}

export function permissionBookmark(admin: boolean, guide: boolean) {
  return admin && guide
}

export function serviceSetup(service: boolean, subject: boolean, catalog: boolean) {
  if (!service || !subject) return 'none'
  return catalog ? 'catalog' : 'connection'
}

export function personalOwner(subject: boolean, host: boolean, personal: boolean, matches: boolean) {
  return subject && host && personal && matches
}

export function accountView(owner: boolean, current: boolean, browser: boolean) {
  if (!owner) return 'redacted'
  return current && browser ? 'personal' : 'denied'
}

export function permissionView(error: boolean, session: boolean, leaving: boolean, subject: boolean) {
  if (error) return 'error'
  if (!session || leaving) return 'waiting'
  return subject ? 'editor' : 'signin'
}

export function savePermission(valid: boolean, changed: boolean, saving: boolean) {
  return valid && changed && !saving
}

export function claimHeading(claim: boolean, resolved: boolean, open: boolean) {
  if (!claim || !resolved) return 'hidden'
  return open ? 'resolution' : 'kind'
}

export function showClaimEvidence(resolved: boolean, claim: boolean, reference: boolean) {
  return resolved && claim && reference
}

export function problemAction(resolved: boolean, disproof: boolean) {
  if (!resolved) return 'contribute'
  return disproof ? 'disproofs' : 'proofs'
}

export function inscriptionDisplay(settled: boolean, hasInscription: boolean, hasAuthor: boolean) {
  if (!settled || !hasInscription) return 'hidden'
  return hasAuthor ? 'named' : 'commit'
}

export function tagAnnotation(background: boolean, dated: boolean, original: boolean, sole: boolean) {
  if (background && dated) return 'date'
  return background && original && sole ? 'unknown' : 'plain'
}

export function validAppearance(name: boolean, layout: boolean, theme: boolean, assistant: boolean, service: boolean) {
  return name && layout && theme && assistant && service
}

export function validService(provided: boolean, id: boolean, slug: boolean) {
  return !provided || (id && slug)
}

export function formulaMatches(problem: boolean, target: boolean, baseline: boolean, digest: boolean) {
  return problem && target && baseline && digest
}

export function contributorView(validId: boolean, loading: boolean, error: boolean, notFound: boolean) {
  if (!validId) return 'invalid'
  if (loading) return 'loading'
  if (error) return 'error'
  return notFound ? 'missing' : 'profile'
}

export function contributorLinkAllowed(validId: boolean, firstAccepted: boolean) {
  return validId && firstAccepted
}

export function workShareAllowed(publicWork: boolean, hasChartedContent: boolean, includesPrivateReview: boolean) {
  return publicWork && hasChartedContent && !includesPrivateReview
}

export function solutionHistoryRole(hasAcceptedSha: boolean, matchesAcceptedSha: boolean) {
  if (!hasAcceptedSha) return 'unsettled'
  return matchesAcceptedSha ? 'first' : 'followup'
}
