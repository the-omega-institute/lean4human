import { useState } from 'react'
import { ArrowLeft } from 'lucide-react'
import { pageHref } from './locale'
import type { Locale } from './locale'
import { messages } from './messages'
import './permissionGuide.css'

const matrixActions = ['publicRead', 'internalRead', 'internalCreate', 'draftRead', 'draftEdit', 'publish', 'policyEdit'] as const
type MatrixAction = typeof matrixActions[number]

// Examples of the shipped defaults. A stored action override can change these results.
const publicRead: MatrixAction[] = ['publicRead']
const viewer: MatrixAction[] = [...publicRead, 'internalRead']
const member: MatrixAction[] = [...viewer, 'internalCreate']
const admin: MatrixAction[] = [...member, 'draftRead', 'draftEdit', 'publish']
const webAdmin: MatrixAction[] = [...admin, 'policyEdit']
const roleExamples: { subject: string; web?: MatrixAction[]; api?: MatrixAction[] }[] = [
  { subject: 'guest', web: publicRead },
  { subject: 'outside', web: publicRead, api: publicRead },
  { subject: 'otherAdmin', web: publicRead, api: publicRead },
  { subject: 'viewer', web: viewer, api: viewer },
  { subject: 'member', web: member, api: member },
  { subject: 'admin', web: webAdmin, api: admin },
  { subject: 'ownOrg', api: admin },
  { subject: 'signedOrg', api: viewer },
  { subject: 'otherOrg', api: publicRead },
  { subject: 'orgServiceAccount', api: publicRead },
  { subject: 'demoted', web: member, api: member },
  { subject: 'revoked', web: publicRead, api: publicRead },
]

function RoleMatrix({ copy }: { copy: Record<string, string> }) {
  const [action, setAction] = useState<MatrixAction>('draftRead')
  function decision(allowed?: MatrixAction[]) {
    if (!allowed) return copy.matrixNA
    return allowed.includes(action) ? copy.matrixAllow : copy.matrixDeny
  }
  return <section className="guide-examples" aria-labelledby="role-matrix-title">
    <h2 id="role-matrix-title">{copy.matrixTitle}</h2>
    <p>{copy.matrixOrigin}</p>
    <p>{copy.matrixAssumptions}</p>
    <label className="matrix-action">{copy.matrixChoose}
      <select value={action} onChange={event => setAction(event.currentTarget.value as MatrixAction)}>
        {matrixActions.map(id => <option key={id} value={id}>{copy['matrix.action.' + id]}</option>)}
      </select>
    </label>
    <table className="role-matrix">
      <caption>{copy['matrix.action.' + action]}</caption>
      <thead><tr><th scope="col">{copy.matrixSubject}</th><th scope="col">{copy.matrixBrowser}</th><th scope="col">{copy.matrixAPI}</th></tr></thead>
      <tbody>{roleExamples.map(row => <tr key={row.subject}><th scope="row">{copy['matrix.subject.' + row.subject]}</th>
        <td>{decision(row.web)}</td><td>{decision(row.api)}</td></tr>)}</tbody>
    </table>
    <p>{copy['matrix.note.' + action]}</p>
    <p>{copy.matrixKeys}</p>
    <p>{copy.matrixSAObserved}</p>
  </section>
}

function ScenarioRecipes({ copy, examples }: { copy: Record<string, string>; examples: readonly string[] }) {
  const [selected, setSelected] = useState(examples[0])
  return <section className="guide-recipes" aria-labelledby="recipe-heading">
    <h2 id="recipe-heading">{copy.recipeHeading}</h2>
    <label>{copy.recipeChoose}
      <select value={selected} onChange={event => setSelected(event.currentTarget.value)}>
        {examples.map(id => <option key={id} value={id}>{copy['recipe.' + id + '.title']}</option>)}
      </select>
    </label>
    <dl className="guide-results">
      {['identity', 'policy', 'check'].map(step => <div key={step}>
        <dt>{copy['recipe.' + step]}</dt>
        <dd>{copy['recipe.' + selected + '.' + step]}</dd>
      </div>)}
    </dl>
    {selected === 'scheduled' && <a href="#service-account-publication">{copy.publicationHeading}</a>}
  </section>
}

function PublicationGuide({ copy, locale }: { copy: Record<string, string>; locale: Locale }) {
  return <section className="guide-examples" aria-labelledby="service-account-publication">
    <h2 id="service-account-publication">{copy.publicationHeading}</h2>
    <p>{copy.publicationGrant} <a href={`https://chrono-app-starter-chronoai.apps.nyxid.ai/${locale}/developers/identity`}>{copy.publicationCredentialLink}</a></p>
    <p>{copy.publicationDelegate}</p>
    <p>{copy.publicationConnection}</p>
    <pre><code>{String.raw`grant_path="api/v1/admin/permissions/actions/problem.publish/service-accounts/$ACCOUNT_ID"
nyxid proxy request "$SERVICE" "$grant_path" --via-service "$CONNECTION_ID" --output json
nyxid proxy request "$SERVICE" "$grant_path" --via-service "$CONNECTION_ID" \
  --method PUT --data "{\"revision\":$REVISION,\"allowed\":true}" --output json`}</code></pre>
    <h3>{copy.publicationInput}</h3>
    <p>{copy.publicationInputText}</p>
    <pre><code>{"(set -C; uuidgen | tr 'A-F' 'a-f' > publication.uuid)"}</code></pre>
    <pre><code>{`{
  "title": "Adding zero to a natural number",
  "statementSlug": "AddingZero",
  "statement": "For every natural number n, n + 0 = n.",
  "source": "Original example for the Lean4Human publishing guide.",
  "assumptions": "The variable n is a natural number, and + is natural-number addition.",
  "tags": [{"category":"form","key":"other","en":"Other","zh":"其他"}],
  "targetRegistration": {
    "kind": "written-result",
    "authors": ["Lean4Human publishing guide contributors"],
    "locator": "Publishing guide, Adding zero to a natural number",
    "priorCredit": "The statement is the standard right identity for natural-number addition.",
    "value": {
      "en": "It computes the sum of any natural number and zero.",
      "zh": "它给出任意自然数与零相加的结果。"
    }
  },
  "leanInputKind": "proposition",
  "leanStatement": "∀ n : Nat, n + 0 = n",
  "translations": {
    "zh": {"title": "自然数加零", "statement": "任意自然数 n 都满足 n + 0 = n。"}
  }
}`}</code></pre>
    <h3>{copy.publicationRequest}</h3>
    <p>{copy.publicationEnv}</p>
    <pre><code>{String.raw`set -euo pipefail
access_token=$(
  printf '%s' "$NYXID_CLIENT_SECRET" | curl -fsS "$NYXID_TOKEN_ENDPOINT" \
    --data-urlencode grant_type=client_credentials \
    --data-urlencode "client_id=$NYXID_CLIENT_ID" \
    --data-urlencode 'client_secret@-' \
    --data-urlencode scope=lean4human:problem.publish | jq -er '.access_token'
)
curl -sS --fail-with-body "$SITE_ORIGIN/api/v1/problems/publications" \
  -H "Authorization: Bearer $access_token" \
  -H "Idempotency-Key: $(cat publication.uuid)" \
  -H 'Content-Type: application/json' \
  --data-binary @problem.json`}</code></pre>
    <h3>{copy.publicationResult}</h3>
    <ul>{['publicationReceipt', 'publicationConflict', 'publicationRevocation', 'publicationRecovery'].map(key =>
      <li key={key}>{copy[key]}</li>)}</ul>
    <p>{copy.publicationEvidence} <a href="https://github.com/the-omega-institute/lean4human/blob/dev/api/src/publication_policy.rs">{copy.publicationProofLink}</a>
      {' · '}<a href="https://github.com/the-omega-institute/lean4human/blob/dev/api/tests/publisher_auth.rs">{copy.publicationHTTPLink}</a></p>
  </section>
}

export function PermissionGuide({ locale }: { locale: Locale }) {
  const copy = messages(locale, 'permissionGuide')
  return <main className="shell permissions permission-guide" aria-labelledby="permission-guide">
    <a className="back-link" href={pageHref(locale, 'admin')}><ArrowLeft size={15} aria-hidden="true" />{messages(locale, 'permissions').title}</a>
    <header><h1 id="permission-guide" tabIndex={-1}>{copy.title}</h1></header>
    <ScenarioRecipes copy={copy} examples={[
      'indexer', 'qa', 'translation', 'scheduled', 'replay', 'deployment', 'orgKey', 'orgMonitor',
      'memberThread', 'pairedThread', 'browserModeration',
    ]} />
    <div className="guide-paths">
      <section><h2>{copy.configure}</h2>
        <pre aria-hidden="true">{`Browser session
  |
  +-- org admin --> edit policy
  \`-- other role -> deny edit

Personal Key --> user subject
Org Key -------> org subject
Org-owned Service Account
  +-- owner_user_id = org ID
  \`-- signed sub = account ID`}</pre>
        <p>{copy.configureText}</p>
        <p>{copy.set}</p>
      </section>
      <section><h2>{copy.invoke}</h2>
        <pre aria-hidden="true">{`Browser session   -> org role   --+
Agent Key / proxy -> org role   --+-> action rule
Service account   -> account ID --+       |
                                         v
                             automation claims *
                                         |
                                         v
                            resource and revision`}</pre>
        <p>{copy.gateway}</p><p>{copy.checks}</p><p>{copy.identity}</p>
      </section>
    </div>
    <section className="guide-examples">
      <h2>{copy.actionsGuide}</h2>
      <p>{copy.actionsGuideText}</p>
      <dl className="guide-results">{Object.entries(copy).filter(([key]) => key.startsWith('actionGuide.')).map(([key, description]) =>
        <div key={key}><dt><code>{key.slice('actionGuide.'.length)}</code></dt><dd>{description}</dd></div>)}</dl>
    </section>
    <PublicationGuide copy={copy} locale={locale} />
    <RoleMatrix copy={copy} />
    <section className="guide-alternatives">
      <h2>{copy.paths}</h2>
      <p>{copy.pathsIntro}</p>
      <pre aria-hidden="true">{`Agent claim alternatives
  |
  +-- editors AND draft.write
  |
  OR
  |
  \`-- on-call AND release.approve`}</pre>
      <p>{copy.pathsAccessible}</p>
      <dl className="guide-results">
        <div><dt>{copy.pairPass}</dt><dd>{copy.pairPassResult}</dd></div>
        <div><dt>{copy.pairDeny}</dt><dd>{copy.pairDenyResult}</dd></div>
        <div><dt>{copy.webCase}</dt><dd>{copy.webResult}</dd></div>
      </dl>
    </section>
    <section className="guide-examples"><h2>{copy.automation}</h2>
      <pre aria-hidden="true">{`Public index -> public GET
Draft QA -----> problem.read
Translation --> problem.read + problem.edit
Publish job --> problem.publish
Proof replay -> proof.review
Site deploy --> chrono-cd

Private draft read
  +-- Agent Key -------> allowed Agent role + claims
  \`-- Service account -> problem.read grant + scope + claims`}</pre>
    </section>
    <section className="guide-examples"><h2>{copy.compare}</h2>
      <dl className="guide-results">{['your','colleague','org','serviceAccount','rotation','foreign','revoked'].map(kind => <div key={kind}>
        <dt>{copy[kind + 'Key']}</dt><dd>{copy[kind + 'Result']}</dd>
      </div>)}</dl>
    </section>
  </main>
}
